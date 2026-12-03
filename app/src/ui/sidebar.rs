use super::*;
use gpui_kit::base::ElementExt as _;

pub(super) use crate::workspaces::WorkspaceGroups;

/// The width of the bar that stands in for a project's name.
pub(super) const PROJECT_NAME_WIDTH: f32 = 64.;

/// What the tree under a project row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Board {
    /// The board's rows, muted while the server is stopped.
    Rows,
    /// The loading skeleton: the board has not come, or is not live.
    Loading,
    /// Nothing: nothing is loading, and the project row's badge or ⚠ says why.
    Nothing,
}

impl Project {
    fn server_starting(&self) -> bool {
        self.daemon_update
            .server
            .as_ref()
            .is_some_and(|server| server.starting)
    }

    /// Whether anything is on its way from the server. Nothing is once the
    /// server stopped with no start in flight, or a start or attach failed;
    /// the badge, the ⚠ and Start server carry those states.
    pub(super) fn awaiting_server(&self) -> bool {
        let failed = self.daemon_update.failed && !self.daemon_update.restarting;
        let stopped = self.connection == crate::workbench::Connection::Stopped;
        self.server_starting() || !(failed || stopped)
    }

    /// Whether the board under the project row is live. The title then reads
    /// Reconnecting… or Starting server… whenever the skeleton shows.
    pub(super) fn board(&self) -> Board {
        let starting = self.server_starting();
        let stopped = self.connection == crate::workbench::Connection::Stopped;
        if self.state.is_none() {
            return if self.awaiting_server() {
                Board::Loading
            } else {
                Board::Nothing
            };
        }
        // A loaded board gives way only to a start in flight or a stale board
        // poll. A stalled terminal stream also reads Reconnecting… but the
        // board is still current, and a plain stop keeps the rows muted.
        if starting || (self.sidebar_activity.board_stale() && !stopped) {
            Board::Loading
        } else {
            Board::Rows
        }
    }

    pub(super) fn regroup_workspaces(&mut self) {
        if let Some(state) = &self.state {
            self.workspace_groups.regroup(&state.tasks);
        }
    }

    pub(super) fn reveal_workspace(&mut self, id: &str) {
        if self.workspace_groups.reveal(id) {
            self.project_open = true;
        }
    }

    fn pointer_inside_sidebar(&self, window: &Window) -> bool {
        (self.managed || self.projects_open || self.grid.is_some())
            && self
                .sidebar_bounds
                .get()
                .is_some_and(|bounds| bounds.contains(&window.mouse_position()))
    }

    pub(super) fn update_sidebar_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.pointer_inside_sidebar(window);
        if !self.sidebar_activity.set_inside(inside, Instant::now()) {
            return;
        }
        self._sidebar_idle = None;
        if !inside {
            self._sidebar_idle = Some(cx.spawn_in(window, async move |view, cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = view.update_in(cx, |view, window, cx| {
                    if view.pointer_inside_sidebar(window) {
                        view.sidebar_activity.set_inside(true, Instant::now());
                    } else if view.sidebar_activity.can_regroup(Instant::now()) {
                        view.regroup_workspaces();
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn project_tree(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.project_tree_with(None, window, cx)
    }

    /// The project's name once it is known: the board's, else its saved
    /// folder's. None before then, so nothing shows a made-up name.
    pub(super) fn known_name(&self) -> Option<String> {
        if let Some(state) = &self.state {
            return Some(state.repo_name().to_owned());
        }
        let path = self.path.as_ref()?;
        if crate::folder_project::is_scratch(path) {
            return Some("Home".into());
        }
        Some(path.file_name()?.to_string_lossy().into_owned())
    }

    /// The project's activity, or before its board only that it is loading.
    /// A stop or failed start before state reads as the connection does.
    pub(super) fn project_hint(&self) -> String {
        match &self.state {
            Some(state) => self
                .tree_activity
                .project_hint(state, crate::workspace_report::now_ms()),
            None if self.awaiting_server() => "Loading".into(),
            None => self.connection.label().into(),
        }
    }

    /// The project's tree, with a ⚠ at the right end of its row for `error`.
    pub(super) fn project_tree_with(
        &self,
        error: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let error = error.map(str::to_owned);
        let mut content = div().py(px(SPACE_1));
        let repo = self.known_name();
        let activity = self
            .state
            .as_ref()
            .map(|state| {
                self.tree_activity
                    .project(state, crate::workspace_report::now_ms())
            })
            .unwrap_or_default();
        let hint = self.project_hint();
        let owner = cx.weak_entity();
        let toggle =
            |view: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                dismiss_tooltips(window, cx);
                view.project_open = !view.project_open;
                cx.stop_propagation();
                cx.notify();
            };
        let project_row = tree_row(
            0,
            false,
            TreeButton::new("repo")
                .accessibility_label(match &repo {
                    Some(repo) => project_actions::description(repo, self.project_open, &hint),
                    None => format!("Project, {}, {hint}", expanded(self.project_open)),
                })
                .on_click(cx.listener(|view, _, window, cx| {
                    dismiss_tooltips(window, cx);
                    view.project_open = true;
                    cx.emit(ProjectEvent::Selected);
                    cx.notify();
                })),
            Some(
                disclosure_button(
                    "project-disclosure",
                    self.project_open,
                    match &repo {
                        Some(repo) => format!("Project {repo}, {}", expanded(self.project_open)),
                        None => format!("Project, {}", expanded(self.project_open)),
                    },
                )
                .on_click(cx.listener(toggle)),
            ),
            match self.connection.badge() {
                Some(color) => crate::workspaces::icon_with_badge_hint(
                    icon(IconName::Folder),
                    Some(color),
                    PANEL,
                    self.connection.label().into(),
                ),
                None => crate::workspaces::icon_with_badge(
                    icon(IconName::Folder),
                    crate::workspaces::badge_color(BadgeRow::Project, activity),
                    PANEL,
                ),
            },
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .min_w_0()
                .child(match repo {
                    Some(repo) => truncated(repo).into_any_element(),
                    // A bar stands in until the name is known.
                    None => super::skeleton::bar("project-name-loading", PROJECT_NAME_WIDTH, cx)
                        .into_any_element(),
                })
                .when(self.state.as_ref().is_some_and(|state| !state.git), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child("folder"),
                    )
                }),
            // The marks and the ⚠ form one group at the right end. The actions
            // appear on hover to their left, so the marks never move.
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(self.project_actions(window, cx))
                .children(self.state.as_ref().and_then(|state| {
                    crate::workspaces::check_waiting_workspace(state)
                        .map(|task| self.check_wait_mark("project-check-wait", &task.id, cx))
                }))
                .children(
                    error.map(|error| crate::ui::kit::ErrorMark::new("project-error", error)),
                ),
        )
        .id("sidebar-project")
        .group("project-row")
        .track_focus(&self.project_focus)
        .when(self.icon_tooltips.borrow().sidebar_pause.is_none(), |row| {
            row.managed_tooltip_with(
                Some(Placement::Bottom),
                move |cx| LiveTooltip::build(TooltipText::Project(owner.clone()), cx),
                window,
                cx,
            )
        });
        let menu_owner = cx.weak_entity();
        let project_row = ContextMenu::new("project-context-menu", &self.project_menu)
            .menu_width(px(200.))
            .items(move |window, cx| {
                dismiss_tooltips(window, cx);
                commands::project_menu_items(menu_owner.clone(), true, cx)
            })
            .child(project_row)
            .into_any_element();
        content = content.child(self.project_workspace_form(project_row, cx));
        if self.project_open {
            // Cached board data stays visible but muted while the server is stopped.
            let opacity = match self.board() {
                Board::Rows => self.connection.data_opacity(),
                Board::Loading | Board::Nothing => 1.,
            };
            content = content.child(
                self.workspace_tree(window, cx)
                    .when(opacity < 1., |tree| tree.opacity(opacity)),
            );
        }
        content
    }

    pub(super) fn workspace_tree(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut content = div();
        let board = self.board();
        if board == Board::Loading {
            content = content.child(super::skeleton::tree_rows("sidebar-loading", 1, cx));
        }
        if board == Board::Rows {
            if let Some(state) = &self.state {
                content = content.child(self.workspace_row(&state.root, window, cx));
                for task in self
                    .workspace_groups
                    .active
                    .iter()
                    .filter_map(|id| state.workspace(id))
                {
                    content = content.child(self.workspace_row(task, window, cx));
                }
                let settled_count = self.workspace_groups.settled.len();
                let settled_open = self.workspace_groups.settled_open();
                let toggle = |view: &mut Self,
                              _: &ClickEvent,
                              window: &mut Window,
                              cx: &mut Context<Self>| {
                    view.regroup_workspaces();
                    view.workspace_groups.toggle_settled();
                    dismiss_tooltips(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                };
                content = content.child(tree_row(
                    1,
                    false,
                    TreeButton::new("settled")
                        .accessibility_label(format!(
                            "Settled, {} workspaces, {}",
                            settled_count,
                            expanded(settled_open)
                        ))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.regroup_workspaces();
                            view.workspace_groups.open_settled();
                            dismiss_tooltips(window, cx);
                            cx.notify();
                        })),
                    Some(
                        disclosure_button(
                            "settled-disclosure",
                            settled_open,
                            format!("Settled, {}", expanded(settled_open)),
                        )
                        .on_click(cx.listener(toggle)),
                    ),
                    icon(IconName::Archive).text_color(rgb(MUTED)),
                    div().text_color(rgb(MUTED)).child("Settled"),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(SPACE_1))
                        .text_right()
                        .text_size(px(DETAIL_TEXT))
                        .text_color(rgb(MUTED))
                        .child(settled_count.to_string())
                        .children((state.archive_bad_rows > 0).then(|| {
                            div().flex().items_center().gap(px(SPACE_1))
                                .child(format!("{} skipped", state.archive_bad_rows))
                                .child(crate::ui::kit::ErrorMark::new("archive-bad-rows", format!(
                                    "Skipped unreadable archived task records: {}. See the server log.", state.archive_bad_rows
                                )))
                        })),
                ));
                for task in self
                    .workspace_groups
                    .visible_settled(&self.selected)
                    .into_iter()
                    .filter_map(|id| state.workspace(id))
                {
                    content = content.child(self.workspace_row(task, window, cx));
                }
                if settled_open && settled_count > 0 {
                    content = content.child(tree_row(
                        2,
                        false,
                        TreeButton::new("settled-search")
                            .accessibility_label(format!(
                                "Search settled, {settled_count} workspaces"
                            ))
                            .on_click(cx.listener(|_, _, window, cx| {
                                dismiss_tooltips(window, cx);
                                cx.emit(super::project_window::switcher::SearchSettled);
                            })),
                        None,
                        div(),
                        div().text_color(rgb(MUTED)).child("Search settled…"),
                        div()
                            .flex_none()
                            .text_right()
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(settled_count.to_string()),
                    ));
                }
            }
        }
        content
    }

    pub(super) fn projects(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar_bounds = self.sidebar_bounds.clone();
        // This panel's project row carries the poll error that its
        // bottom line used to show.
        let content = self.project_tree_with(self.error.as_deref(), window, cx);
        div()
            .id("projects-panel")
            .relative()
            .on_hover(cx.listener(|view, _, window, cx| view.update_sidebar_pointer(window, cx)))
            .w(px(if self.grid.is_some() {
                260.
            } else {
                self.live_panel_widths.0
            }))
            .flex_none()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .child(header("Projects").child(div().flex_1()).child(icon_button(
                "hide-projects",
                IconName::PanelLeftClose,
                "Hide Projects",
                &self.icon_tooltips,
                cx.listener(|view, _, window, cx| view.set_dock(Dock::Projects, false, window, cx)),
            )))
            .child(scroll_view(
                "projects-scroll".into(),
                &self.project_scroll,
                content,
            ))
            .child(
                canvas(
                    move |bounds, _, _| sidebar_bounds.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }

    pub(super) fn overlap_mark(
        &self,
        task: &TaskInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tooltip = commands::overlap_tooltip(task)?;
        let fixture_min_peers =
            if std::env::var("TREADLE_FIXTURE_OVERLAP_PEERS").as_deref() == Ok("1") {
                1
            } else {
                2
            };
        let fixture = std::env::var_os("TREADLE_FIXTURE_RUN").is_some()
            && task.id == "workspace"
            && task
                .workspace_status
                .context
                .iter()
                .filter(|context| context.conflict && !context.ignored)
                .count()
                >= fixture_min_peers
            && task
                .workspace_status
                .context
                .iter()
                .filter(|context| context.conflict && !context.ignored)
                .all(|context| !context.tell || context.told_at.is_some());
        let capture_menu = fixture
            && std::env::var("TREADLE_FIXTURE_OVERLAP_MENU").as_deref() == Ok(task.id.as_str());
        let capture_tooltip =
            fixture && std::env::var("TREADLE_FIXTURE_COLLISION_TOOLTIP").as_deref() == Ok("1");
        let fixture_seen = self.icon_tooltips.clone();
        let fixture_owner = cx.weak_entity();
        let fixture_id = task.id.clone();
        let fixture_text = tooltip.clone();

        let owner = cx.weak_entity();
        let id = task.id.clone();
        let peer = commands::first_overlap_peer(task)?;
        let click_id = id.clone();
        let label = Button::new(SharedString::from(format!("workspace-overlap-{}", task.id)))
            .ghost()
            .h(px(ROW))
            .w(px(ROW))
            .p_0()
            .accessibility_label(tooltip.clone())
            .on_click(cx.listener(move |view, _, window, cx| {
                dismiss_tooltips(window, cx);
                cx.stop_propagation();
                view.open_workspace_overlap(&click_id, &peer, window, cx);
            }))
            .child(status_marks::observed_icon(
                Icon::from(IconName::TriangleAlert)
                    .size(px(ICON))
                    .text_color(rgb(AMBER)),
            ));
        Some(
            div()
                .id(SharedString::from(format!(
                    "workspace-overlap-mark-{}",
                    task.id
                )))
                .test_support()
                .child(
                    ContextMenu::new(
                        SharedString::from(format!("workspace-overlap-menu-{}", task.id)),
                        self.overlap_menus
                            .get(&task.id)
                            .unwrap_or(&self.project_menu),
                    )
                    .menu_width(px(240.))
                    .child(label)
                    .items(move |_, cx| commands::overlap_menu_items(owner.clone(), &id, cx)),
                )
                .when(capture_menu || capture_tooltip, |mark| {
                    mark.on_prepaint(move |bounds, window, cx| {
                        if fixture_seen.borrow().fixture_collision_shown {
                            return;
                        }
                        fixture_seen.borrow_mut().fixture_collision_shown = true;
                        let owner = fixture_owner.clone();
                        let id = fixture_id.clone();
                        let text = fixture_text.clone();
                        window.defer(cx, move |window, cx| {
                            if capture_menu {
                                let Some(project) = owner.upgrade() else {
                                    return;
                                };
                                let view = project.read(cx);
                                let menu = view
                                    .overlap_menus
                                    .get(&id)
                                    .unwrap_or(&view.project_menu)
                                    .clone();
                                let focus = view.project_focus.clone();
                                let entries = commands::overlap_menu_items(owner, &id, cx);
                                dismiss_tooltips(window, cx);
                                menu.update(cx, |menu, cx| {
                                    menu.open_for(
                                        entries,
                                        gpui_cn::MenuAnchor::Point(bounds.bottom_left()),
                                        &focus,
                                        window,
                                        cx,
                                    )
                                });
                            } else if let Some(overlay) = gpui_cn::TooltipHost::overlay(window, cx)
                            {
                                let request =
                                    gpui_kit::base::TooltipRequest::new(bounds, move |_, cx| {
                                        LiveTooltip::build(TooltipText::Name(text.clone()), cx)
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
                .managed_tooltip_with(
                    Some(Placement::Bottom),
                    move |cx| LiveTooltip::build(TooltipText::Name(tooltip.clone()), cx),
                    window,
                    cx,
                )
                .into_any_element(),
        )
    }

    pub(super) fn owner_row(
        &self,
        task: &TaskInfo,
        _activity: Activity,
        selected: bool,
        has_agents: bool,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let members = self
            .state
            .as_ref()
            .map(|state| crate::workspaces::agents(state, &task.id))
            .unwrap_or_default();
        let projected = crate::workspaces::workspace_presentation(task, &members);
        let task = &projected;
        let id = task.id.clone();
        let pending_plan = task.workspace_status.plan_pending();
        let available = self.grid.is_none() || self.visible_ids().contains(&id);
        let menu_open = self
            .workspace_menus
            .get(&task.id)
            .is_some_and(|menu| menu.read(cx).is_open())
            || self
                .overlap_menus
                .get(&task.id)
                .is_some_and(|menu| menu.read(cx).is_open());
        let owner = cx.weak_entity();
        let tooltip_id = id.clone();
        let fixture_owner = cx.weak_entity();
        let fixture_task = id.clone();
        let fixture_tooltips = self.icon_tooltips.clone();
        let disclosure_id = id.clone();
        let disclosure = (has_agents && !task.settled).then(|| {
            disclosure_button(
                format!("workspace-disclosure-{id}"),
                open,
                format!("{} agents, {}", task.title, expanded(open)),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                view.workspace_ui.toggle(&disclosure_id);
                dismiss_tooltips(window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
        });
        let show_status =
            task.workspace_status.needs_you() || task.workspace_status.key == "retrying";
        let mut branch_status = show_status.then(|| {
            row_status_tooltip(
                div().child(
                    crate::workspaces::workspace_trailing_mark(task)
                        .unwrap()
                        .id("branch-status"),
                ),
                task,
                !menu_open && self.icon_tooltips.borrow().sidebar_pause.is_none(),
                window,
                cx,
            )
            .into_any_element()
        });
        let overlap = self.overlap_mark(task, window, cx);
        let check_wait = (task.workspace_status.check_slot_wait && overlap.is_none()).then(|| {
            self.check_wait_mark(format!("workspace-check-wait-{}", task.id), &task.id, cx)
        });
        let row =
            tree_row(
                if task.settled { 2 } else { 1 },
                selected,
                TreeButton::new(SharedString::from(format!("workspace-{id}")))
                    .disabled(!available)
                    .accessibility_label(row_description(task, &members))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        dismiss_tooltips(window, cx);
                        if pending_plan {
                            view.open_plan_review(id.clone(), window, cx);
                        } else {
                            view.select(&id, window, cx);
                        }
                    })),
                disclosure,
                workspace_mark_scope(
                    row_status_tooltip(
                        crate::workspaces::workspace_mark(task, PANEL).children(
                            (task.workspace_status.key == "merged" && !task.settled).then(|| {
                                div()
                                    .id("workspace-merged-mark")
                                    .role(Role::Label)
                                    .aria_label("Merged")
                                    .test_support()
                                    .absolute()
                                    .right(px(-2.))
                                    .top(px(-3.))
                                    .text_size(px(9.))
                                    .line_height(px(10.))
                                    .text_color(rgb(MUTED))
                                    .child("✓")
                            }),
                        ),
                        task,
                        !menu_open && self.icon_tooltips.borrow().sidebar_pause.is_none(),
                        window,
                        cx,
                    ),
                    task,
                ),
                div()
                    .min_w_0()
                    .child(workspace_identity(workspace_row_label(task, &members))),
                // The age and marks form one group right before the count.
                div()
                    .id("workspace-row-marks")
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(crate::workspaces::need_age(
                        task.need_since,
                        crate::workspace_report::now_ms(),
                    ))
                    .children(check_wait)
                    .children(overlap)
                    .child(trailing(branch_status.take(), Some(&task.progress))),
            )
            .id(SharedString::from(format!("workspace-row-{}", task.id)))
            .when(menu_open && !selected, |row| row.bg(rgb(HOVER)))
            .when(
                std::env::var_os("TREADLE_FIXTURE_RUN").is_some()
                    && std::env::var("TREADLE_FIXTURE_OVERLAP_REPORT").as_deref()
                        == Ok(task.id.as_str())
                    && task.workspace_status.context.len() >= 2
                    && task.workspace_status.context.iter().all(|context| {
                        !context.conflict && context.summary.contains("merges cleanly")
                    }),
                |row| {
                    row.on_prepaint(move |_, window, cx| {
                        if fixture_tooltips.borrow().fixture_collision_shown {
                            return;
                        }
                        fixture_tooltips.borrow_mut().fixture_collision_shown = true;
                        let owner = fixture_owner.clone();
                        let id = fixture_task.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                let peer = view
                                    .state
                                    .as_ref()
                                    .and_then(|state| state.workspace(&id))
                                    .and_then(|task| task.workspace_status.context.first())
                                    .and_then(|context| context.peer.clone());
                                if let Some(peer) = peer {
                                    view.open_workspace_overlap(&id, &peer, window, cx);
                                }
                            });
                        });
                    })
                },
            )
            .when(
                !menu_open && self.icon_tooltips.borrow().sidebar_pause.is_none(),
                |row| {
                    row.managed_tooltip_with(
                        Some(Placement::Bottom),
                        move |cx| {
                            LiveTooltip::build(
                                TooltipText::Workspace(owner.clone(), tooltip_id.clone()),
                                cx,
                            )
                        },
                        window,
                        cx,
                    )
                },
            )
            .into_any_element();
        let menu_owner = cx.weak_entity();
        let menu_id = task.id.clone();
        let row = if let Some(menu) = self.workspace_menus.get(&task.id) {
            ContextMenu::new(
                SharedString::from(format!("workspace-menu-{}", task.id)),
                menu,
            )
            .h(px(ROW))
            .w_full()
            .flex()
            .flex_col()
            .items_stretch()
            .menu_width(px(220.))
            .items(move |window, cx| {
                dismiss_tooltips(window, cx);
                commands::workspace_menu_items(menu_owner.clone(), &menu_id, cx)
            })
            .child(row)
            .into_any_element()
        } else {
            row
        };
        row
    }
}

fn row_status_tooltip(
    mark: Div,
    task: &TaskInfo,
    enabled: bool,
    window: &mut Window,
    cx: &mut Context<Project>,
) -> impl IntoElement + use<> {
    let owner = cx.weak_entity();
    let id = task.id.clone();
    mark.id("workspace-status-glyph")
        .role(Role::Label)
        .aria_label(task.workspace_status.short_name())
        .test_support()
        .when(enabled, |mark| {
            mark.managed_tooltip_with(
                Some(Placement::Bottom),
                move |cx| LiveTooltip::build(TooltipText::Status(owner.clone(), id.clone()), cx),
                window,
                cx,
            )
        })
}

pub(super) struct SidebarActivity {
    outside_since: Option<Instant>,
    /// The board poll is stale (`StatePollHealth`), apart from any terminal
    /// stream: the loading skeleton keys off this, not `connection`.
    board_stale: bool,
}

impl Default for SidebarActivity {
    fn default() -> Self {
        Self {
            outside_since: Some(Instant::now()),
            board_stale: false,
        }
    }
}

impl SidebarActivity {
    pub(super) fn board_stale(&self) -> bool {
        self.board_stale
    }

    /// Records whether the board poll is stale; true when that changed.
    pub(super) fn set_board_stale(&mut self, stale: bool) -> bool {
        std::mem::replace(&mut self.board_stale, stale) != stale
    }

    fn set_inside(&mut self, inside: bool, now: Instant) -> bool {
        match (inside, self.outside_since.is_some()) {
            (true, true) => {
                self.outside_since = None;
                true
            }
            (false, false) => {
                self.outside_since = Some(now);
                true
            }
            _ => false,
        }
    }

    pub(super) fn can_regroup(&self, now: Instant) -> bool {
        self.outside_since
            .is_some_and(|since| now.duration_since(since) >= Duration::from_secs(2))
    }
}

fn workspace_mark_scope(mark: impl IntoElement, task: &TaskInfo) -> AnyElement {
    let prefix = if task.workspace_status.plan_pending() {
        "workspace-plan-mark"
    } else {
        "workspace-mark"
    };
    div()
        .id(SharedString::from(format!("{prefix}-{}", task.id)))
        .size(px(ICON))
        .flex_none()
        .child(mark)
        .into_any_element()
}

fn workspace_metadata(task: &TaskInfo) -> String {
    if task.id == "root" {
        return format!(
            "{} · project folder",
            task.branch.as_deref().unwrap_or("HEAD")
        );
    }
    let agent = task
        .agent
        .as_deref()
        .filter(|agent| !agent.trim().is_empty());
    let identity = match (task.profile.as_deref(), agent) {
        (Some(profile), Some(agent)) if !profile.starts_with(&format!("{agent}:")) => {
            format!("{agent}:{profile}")
        }
        (Some(profile), _) => profile.to_owned(),
        (None, Some(agent)) => agent.to_owned(),
        (None, None) => "no agent".to_owned(),
    };
    format!(
        "{} · {identity}",
        task.branch.clone().unwrap_or_else(|| workspace_name(task))
    )
}

pub(super) fn workspace_description(task: &TaskInfo) -> String {
    let name = workspace_name(task);
    let name = if name != task.title && !task.title.is_empty() {
        format!("{name}, {}", task.title)
    } else {
        name
    };
    format!("{name}, {}", task.workspace_status.short_name())
}

pub(super) fn workspace_tooltip(task: &TaskInfo, _activity: Activity) -> String {
    // Labels may span lines; join them before capping so the whole name stays.
    let name = crate::workspaces::full_workspace_name(task)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let name = crate::short_text::clip(&name, crate::short_text::Limit::Tooltip);
    if task.id == "root" {
        name
    } else {
        format!("{name} ({})", task.id)
    }
}

pub(super) fn workspace_name(task: &TaskInfo) -> String {
    crate::workspaces::workspace_name(task).to_owned()
}

/// Default and `workspace new` workspaces have no task title of their own,
/// so their row takes the title their agent gives its chat. Every other row
/// keeps its workspace name.
pub(super) fn workspace_row_label(task: &TaskInfo, members: &[&TaskInfo]) -> String {
    let untitled = task.id == "root" || (task.manual && task.workspace.is_none());
    untitled
        .then(|| {
            std::iter::once(task)
                .chain(members.iter().copied())
                .find_map(|member| member.chat_title.as_deref())
                .map(str::trim)
                .filter(|title| !title.is_empty())
        })
        .flatten()
        .map(|title| crate::short_text::clip(title, crate::short_text::Limit::Row))
        .unwrap_or_else(|| workspace_name(task))
}

/// The row's accessible name leads with what the row shows.
fn row_description(task: &TaskInfo, members: &[&TaskInfo]) -> String {
    let label = workspace_row_label(task, members);
    if label == workspace_name(task) {
        workspace_description(task)
    } else {
        format!("{label}, {}", workspace_description(task))
    }
}

fn workspace_identity(name: String) -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .child(
            truncated(name.clone())
                .id("workspace-name")
                .role(Role::Label)
                .aria_label(name)
                .test_support()
                .flex_shrink_0()
                .max_w_full(),
        )
}
#[cfg(test)]
mod tests {
    use super::super::{
        specs_panel::{glyph, status_color},
        test_support::task,
    };
    use super::*;
    use crate::workbench::Connection;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    /// A project tree in the sidebar's width, with `error` on its row.
    struct Tree(Entity<Project>, Option<&'static str>);
    impl Render for Tree {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let error = self.1;
            self.0.update(cx, |view, cx| {
                div()
                    .w(px(PROJECT_WIDTH))
                    .child(view.project_tree_with(error, window, cx))
            })
        }
    }

    fn open_tree(
        cx: &mut TestAppContext,
        socket: &str,
        error: Option<&'static str>,
    ) -> (AnyWindowHandle, Entity<Project>) {
        cx.background_executor.allow_parking();
        let endpoint = crate::daemon::Endpoint::unix(socket);
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(400.), px(400.)), |window, cx| {
            let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            project = Some(view.clone());
            let host = cx.new(|_| Tree(view, error));
            gpui_kit::base::Root::new(host, window, cx)
        });
        (window.into(), project.unwrap())
    }

    fn board_state() -> State {
        let mut row = task("t1", "m");
        row.branch = Some("treadle/loading-rows".into());
        super::super::test_support::state(
            vec![super::super::test_support::module("m", None)],
            vec![row],
        )
    }

    fn server(connection: daemon::ServerConnection, starting: bool) -> daemon::ServerStatus {
        daemon::ServerStatus {
            connection,
            stop: (connection == daemon::ServerConnection::Stopped).then(Default::default),
            as_of_ms: None,
            starting,
            start_failed: None,
            restarted: None,
        }
    }

    /// Whether the tree shows the skeleton, and how many workspace rows.
    fn shown(cx: &mut TestAppContext, window: AnyWindowHandle) -> (bool, usize) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let loading = window.try_find("sidebar-loading").inspect(|group| {
                assert_eq!(group.role(), Some(Role::Status));
                assert_eq!(group.label(), Some("Loading"));
            });
            (loading.is_some(), window.find_all("workspace-name").len())
        })
        .unwrap()
    }

    fn stopped_badge(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
        cx.update_window(window, |_, window, _| {
            window
                .within("sidebar-project")
                .try_find("activity-badge")
                .and_then(|badge| badge.label().map(str::to_owned))
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn a_project_with_no_state_shows_the_skeleton_and_no_waiting_text(cx: &mut TestAppContext) {
        let (window, project) = open_tree(cx, "/tmp/treadle-sidebar-no-state.sock", None);
        for (connection, starting) in [
            (Connection::Connected, false),
            (Connection::Reconnecting, false),
            (Connection::Stopped, true),
        ] {
            project.update(cx, |view, cx| {
                view.connection = connection;
                view.daemon_update.server =
                    starting.then(|| server(daemon::ServerConnection::Stopped, true));
                cx.notify();
            });
            assert_eq!(shown(cx, window), (true, 0), "{connection:?}");
            cx.update_window(window, |_, window, _| {
                assert!(window.try_find("waiting-for-daemon").is_none());
                // Only the project row and the three skeleton rows: no text
                // line under them.
                let project = window.find("project-context-menu").bounds();
                assert_eq!(project.size.height, px(ROW));
                let loading = window.find("sidebar-loading").bounds();
                assert_eq!(loading.top(), project.bottom());
                assert_eq!(loading.size.height, px(3. * ROW));
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn before_state_the_project_row_shows_its_saved_name_or_a_bar(cx: &mut TestAppContext) {
        let (window, project) = open_tree(cx, "/tmp/treadle-sidebar-name.sock", None);
        let row = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let bar = window
                    .try_find("project-name-loading")
                    .map(|bar| bar.bounds());
                (window.find("repo").label().map(str::to_owned), bar)
            })
            .unwrap()
        };
        let (label, bar) = row(cx);
        assert_eq!(label.as_deref(), Some("Project, expanded, Loading"));
        let bar = bar.expect("a bar stands in for the unknown name");
        assert_eq!(
            bar.size,
            size(px(PROJECT_NAME_WIDTH), px(skeleton::BAR_HEIGHT))
        );
        project.update(cx, |view, cx| {
            view.connection = Connection::Stopped;
            cx.notify();
        });
        assert_eq!(
            row(cx).0.as_deref(),
            Some("Project, expanded, Server stopped")
        );
        project.update(cx, |view, cx| {
            view.connection = Connection::Connected;
            view.path = Some("/fixture/sample-app".into());
            cx.notify();
        });
        assert_eq!(
            row(cx),
            (Some("Project sample-app, expanded, Loading".into()), None)
        );
        project.update(cx, |view, _| view.path = None);
        project.update(cx, |view, cx| {
            let mut state = board_state();
            state.repo = "/fixture/board-name".into();
            view.state = Some(state);
            cx.notify();
        });
        let (label, bar) = row(cx);
        assert!(label.unwrap().starts_with("Project board-name, expanded, "));
        assert_eq!(bar, None);
    }

    #[gpui_kit::test]
    fn stopped_or_a_failed_attach_before_state_shows_nothing_but_its_mark(cx: &mut TestAppContext) {
        let (window, project) = open_tree(
            cx,
            "/tmp/treadle-sidebar-no-state-stopped.sock",
            Some("Could not attach"),
        );
        project.update(cx, |view, cx| {
            view.connection = Connection::Stopped;
            let mut stopped = server(daemon::ServerConnection::Stopped, false);
            stopped.start_failed = Some("address in use".into());
            view.daemon_update.server = Some(stopped);
            cx.notify();
        });
        assert_eq!(shown(cx, window), (false, 0));
        assert_eq!(stopped_badge(cx, window).as_deref(), Some("Server stopped"));
        project.update(cx, |view, cx| {
            view.connection = Connection::Connected;
            view.daemon_update.server = None;
            view.daemon_update.failed = true;
            cx.notify();
        });
        assert_eq!(shown(cx, window), (false, 0));
        cx.update_window(window, |_, window, _| {
            assert!(window.try_find("project-error").is_some(), "the ⚠ stays");
            assert!(window.try_find("waiting-for-daemon").is_none());
        })
        .unwrap();
        project.update(cx, |view, cx| {
            view.daemon_update.restarting = true;
            cx.notify();
        });
        assert_eq!(shown(cx, window), (true, 0), "a retry is loading");
    }

    #[gpui_kit::test]
    fn a_stale_board_poll_gives_way_to_the_skeleton_until_it_answers(cx: &mut TestAppContext) {
        let (window, project) = open_tree(cx, "/tmp/treadle-sidebar-reconnect.sock", None);
        let sync = |cx: &mut TestAppContext, health: daemon::StatePollHealth| {
            cx.update_window(window, |_, window, cx| {
                project.update(cx, |view, cx| {
                    view.sync_connection(&health, true, window, cx);
                    view.connection
                })
            })
            .unwrap()
        };
        project.update(cx, |view, _| view.state = Some(board_state()));
        assert_eq!(sync(cx, Default::default()), Connection::Connected);
        let (loading, rows) = shown(cx, window);
        assert!(!loading && rows > 0, "Connected shows the rows");
        // The title reads Reconnecting… over the skeleton.
        assert_eq!(
            sync(cx, daemon::StatePollHealth::failing(3)),
            Connection::Reconnecting
        );
        assert_eq!(shown(cx, window), (true, 0));
        assert_eq!(sync(cx, Default::default()), Connection::Connected);
        assert_eq!(
            shown(cx, window),
            (false, rows),
            "the rows come back with no placeholder left"
        );
        // A stalled terminal stream reads Reconnecting… but the board is current.
        project.update(cx, |view, cx| {
            view.connection = Connection::Reconnecting;
            cx.notify();
        });
        assert_eq!(shown(cx, window), (false, rows));
    }

    #[gpui_kit::test]
    fn a_server_start_shows_the_skeleton_and_a_plain_stop_keeps_the_rows(cx: &mut TestAppContext) {
        let (window, project) = open_tree(cx, "/tmp/treadle-sidebar-restart.sock", None);
        let set = |cx: &mut TestAppContext, server: Option<daemon::ServerStatus>, stale: bool| {
            project.update(cx, |view, cx| {
                view.state = Some(board_state());
                view.connection = Connection::Stopped;
                view.sidebar_activity.set_board_stale(stale);
                view.daemon_update.server = server;
                cx.notify();
            });
            shown(cx, window)
        };
        let (_, rows) = set(cx, None, false);
        assert!(rows > 0);
        for stale in [false, true] {
            assert_eq!(
                set(
                    cx,
                    Some(server(daemon::ServerConnection::Stopped, true)),
                    stale
                ),
                (true, 0),
                "Starting server…"
            );
            assert_eq!(
                set(
                    cx,
                    Some(server(daemon::ServerConnection::Stopped, false)),
                    stale
                ),
                (false, rows),
                "a plain stop keeps its muted rows"
            );
            assert_eq!(stopped_badge(cx, window).as_deref(), Some("Server stopped"));
        }
        let mut failed = server(daemon::ServerConnection::Stopped, false);
        failed.start_failed = Some("address in use".into());
        assert_eq!(set(cx, Some(failed), true), (false, rows), "a failed start");
    }

    #[gpui_kit::test]
    fn workspace_identity_shows_only_the_name_and_truncates_to_fit(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        struct Identity {
            task: TaskInfo,
            width: f32,
        }
        impl Render for Identity {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .w(px(self.width))
                    .text_size(px(SMALL_TEXT))
                    .child(workspace_identity(workspace_name(&self.task)))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut host = None;
        let window = cx.open_window(size(px(400.), px(80.)), |window, cx| {
            let view = cx.new(|_| Identity {
                task: TaskInfo {
                    id: "t342".into(),
                    branch: Some("treadle/report-pages".into()),
                    ..Default::default()
                },
                width: 300.,
            });
            host = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let host = host.unwrap();
        let mut natural = px(0.);
        for width in [300., 95., 60.] {
            host.update(cx, |host, cx| {
                host.width = width;
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let name = window.find("workspace-name");
                assert_eq!(name.label(), Some("report-pages"));
                assert!(window.try_find("workspace-task-id").is_none());
                let name = name.bounds();
                assert!(name.size.width <= px(width));
                if width == 300. {
                    natural = name.size.width;
                }
                if width == 60. {
                    assert!(name.size.width < natural);
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn workspace_row_groups_its_age_and_mark_right_before_a_text_width_count(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt as _;
        struct Row(Entity<Project>);
        impl Render for Row {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let Some(task) = view
                        .state
                        .as_ref()
                        .and_then(|state| state.workspace("t726"))
                        .cloned()
                    else {
                        return div();
                    };
                    div().w(px(PROJECT_WIDTH)).child(view.owner_row(
                        &task,
                        Activity::Quiet,
                        false,
                        false,
                        false,
                        window,
                        cx,
                    ))
                })
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = crate::daemon::Endpoint::unix("/tmp/treadle-row-trail-group.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(400.), px(80.)), |window, cx| {
            let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            project = Some(view.clone());
            let host = cx.new(|_| Row(view));
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        let mut count_right = None;
        for branch in [
            "treadle/fixture-request-with-a-long-workspace-name",
            "treadle/short",
        ] {
            project.update(cx, |view, cx| {
                let mut row = task("t726", "m");
                row.branch = Some(branch.into());
                row.progress = daemon::Progress { done: 0, total: 2 };
                row.need_since = Some(crate::workspace_report::now_ms() - 5 * 60_000);
                row.workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("plan_pending");
                view.state = Some(super::super::test_support::state(
                    vec![super::super::test_support::module("m", None)],
                    vec![row],
                ));
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let name = window.find("workspace-name").bounds();
                // The group starts with the age: name ……… 5m ◐ 0/2
                let age = window.find("workspace-row-marks").bounds();
                let mark = window
                    .within("workspace-row-marks")
                    .find("workspace-status-glyph")
                    .bounds();
                let count = window.find("tree-progress").bounds();
                assert!(name.right() <= age.left(), "{name:?} before {age:?}");
                assert!(mark.left() - age.left() > px(8.), "the age comes first");
                assert_eq!(age.right(), count.right());
                assert!(mark.right() <= count.left());
                assert!(
                    count.left() - mark.right() <= px(SPACE_1 + 0.5),
                    "{mark:?} sits right before {count:?}"
                );
                assert!(count.size.width < px(24.), "only as wide as 0/2");
                assert_eq!(*count_right.get_or_insert(count.right()), count.right());
                if branch == "treadle/short" {
                    assert!(
                        age.left() - name.right() > px(40.),
                        "the group stays at the right edge"
                    );
                } else {
                    assert!(
                        age.left() - name.right() <= px(SPACE_2),
                        "a long name takes the rest of the row"
                    );
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn workspace_row_icons_sit_left_of_the_step_count(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        struct Row(Entity<Project>);
        impl Render for Row {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let task = view
                        .state
                        .as_ref()
                        .unwrap()
                        .workspace("t725")
                        .unwrap()
                        .clone();
                    div().w(px(320.)).child(view.owner_row(
                        &task,
                        Activity::Quiet,
                        false,
                        false,
                        false,
                        window,
                        cx,
                    ))
                })
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = crate::daemon::Endpoint::unix("/tmp/treadle-row-trail-order.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(400.), px(80.)), |window, cx| {
            let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            view.update(cx, |view, _| {
                let mut row = task("t725", "m");
                row.title = "Row trail".into();
                row.branch = Some("treadle/row-trail-plan-scroll".into());
                row.progress = daemon::Progress { done: 3, total: 5 };
                row.workspace_status = crate::workspace_status::WorkspaceStatus::new("idle");
                row.workspace_status.check_slot_wait = true;
                view.state = Some(super::super::test_support::state(
                    vec![super::super::test_support::module("m", None)],
                    vec![row],
                ));
            });
            project = Some(view.clone());
            let host = cx.new(|_| Row(view));
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        let count = |window: &mut Window| {
            let count = window.find("tree-progress");
            assert_eq!(count.label(), Some("3 of 5 steps complete (60 percent)"));
            count.bounds()
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let count = count(window);
            let clock = window.find("workspace-check-wait-t725").bounds();
            assert!(clock.right() <= count.left(), "{clock:?} left of {count:?}");
        })
        .unwrap();
        project.update(cx, |view, cx| {
            let row = view.state.as_mut().unwrap().workspace_mut("t725").unwrap();
            row.workspace_status = crate::workspaces::collision_test_status();
            row.workspace_status.key = "waiting".into();
            row.workspace_status.source_task = Some("t725".into());
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let count = count(window);
            let overlap = window.find("workspace-overlap-mark-t725").bounds();
            let glyph = window.within("branch-status").find("status-glyph").bounds();
            assert!(
                overlap.right() <= glyph.left(),
                "{overlap:?} left of {glyph:?}"
            );
            assert!(glyph.right() <= count.left(), "{glyph:?} left of {count:?}");
        })
        .unwrap();
    }

    #[test]
    fn workspace_tooltip_shows_only_name_and_id_with_default_omitting_id() {
        let mut workspace = task("t432", "");
        workspace.title = "Retry daemon messages after reconnecting".into();
        workspace.branch = Some("treadle/retry-daemon-messages".into());
        workspace.progress = daemon::Progress { done: 3, total: 5 };
        workspace.workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
        workspace.workspace_status.check_slot_wait = true;
        for activity in [Activity::Quiet, Activity::NeedsYou, Activity::Working] {
            assert_eq!(
                workspace_tooltip(&workspace, activity),
                "retry-daemon-messages (t432)"
            );
        }
        workspace.label = Some("  Retry\n daemon\t messages  ".into());
        assert_eq!(
            workspace_tooltip(&workspace, Activity::Quiet),
            "Retry daemon messages (t432)"
        );
        workspace.label = None;
        workspace.branch = None;
        assert_eq!(
            workspace_tooltip(&workspace, Activity::Quiet),
            "Retry daemon messages after reconnecting (t432)"
        );
        assert_eq!(
            workspace_tooltip(&task("root", ""), Activity::Quiet),
            "Default"
        );
    }

    #[test]
    fn only_default_and_workspace_new_rows_take_their_agents_chat_title() {
        let titled = |id: &str| TaskInfo {
            chat_title: Some(format!("Chat of {id}")),
            ..task(id, "")
        };
        let root = titled("root");
        assert_eq!(workspace_row_label(&root, &[&root]), "Chat of root");
        assert_eq!(workspace_row_label(&task("root", ""), &[]), "Default");
        let mut manual = task("t2", "");
        manual.title = "Try an idea".into();
        manual.manual = true;
        manual.agent = Some("shell".into());
        let guest = TaskInfo {
            workspace: Some("t2".into()),
            ..titled("t3")
        };
        assert_eq!(
            workspace_row_label(&manual, &[&manual, &guest]),
            "Chat of t3"
        );
        assert_eq!(workspace_row_label(&manual, &[&manual]), "Try an idea");
        let mut requested = titled("t4");
        requested.title = "Fix login".into();
        assert_eq!(
            workspace_row_label(&requested, &[&requested]),
            "Fix login",
            "a workspace with its own task keeps its name"
        );
        let long = TaskInfo {
            chat_title: Some("word ".repeat(40)),
            ..task("root", "")
        };
        assert!(
            workspace_row_label(&long, &[]).chars().count()
                <= crate::short_text::Limit::Row.chars()
        );
    }

    #[test]
    fn workspace_labels_and_statuses_match_the_daemon_contract() {
        assert_eq!(workspace_name(&task("root", "")), "Default");
        for (status, expected) in [
            ("done", "✓"),
            ("working", ""),
            ("starting", ""),
            ("waiting", "◐"),
            ("idle", "○"),
            ("draft", "·"),
            ("exited", "✕"),
        ] {
            assert_eq!(glyph(status), expected);
        }
        assert_eq!(status_color("waiting"), AMBER);
    }

    #[test]
    fn completed_workspaces_stay_active_and_explicit_settle_moves_them_immediately() {
        let mut tasks = vec![task("t1", ""), task("t2", "")];
        tasks[0].status = "done".into();
        let mut groups = WorkspaceGroups::default();
        groups.sync(&tasks);
        assert_eq!(groups.active, ["t1", "t2"]);
        groups.regroup(&tasks);
        assert!(groups.settled.is_empty());
        tasks[0].settled = true;
        groups.sync(&tasks);
        assert_eq!(groups.active, ["t2"]);
        assert_eq!(groups.settled, ["t1"]);
        tasks[0].status = "working".into();
        groups.sync(&tasks);
        assert_eq!(groups.settled, ["t1"]);
        tasks[0].status = "done".into();
        tasks[0].settled = false;
        groups.sync(&tasks);
        assert_eq!(groups.active, ["t1", "t2"]);
        assert!(groups.settled.is_empty());
    }

    #[test]
    fn live_fixture_unsettle_stays_active_after_every_poll_and_regroup() {
        let mut state: State =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        let mut owner = task("t6", "");
        owner.title = "Format names".into();
        owner.status = "done".into();
        owner.settled = true;
        state.tasks.push(owner);
        let mut groups = WorkspaceGroups::default();
        groups.sync(&state.tasks);
        assert_eq!(groups.settled, ["t6"]);
        state.tasks.last_mut().unwrap().settled = false;
        for _ in 0..5 {
            groups.sync(&state.tasks);
            assert_eq!(groups.active, ["t1", "t6"]);
            assert!(groups.settled.is_empty());
            groups.regroup(&state.tasks);
        }
    }

    #[test]
    fn sidebar_regrouping_waits_two_seconds_and_reentry_cancels_eligibility() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut activity = SidebarActivity {
            outside_since: None,
            board_stale: false,
        };
        assert!(!activity.can_regroup(start));
        assert!(activity.set_inside(false, start));
        assert!(!activity.can_regroup(start + Duration::from_millis(1999)));
        assert!(activity.can_regroup(start + Duration::from_secs(2)));
        assert!(activity.set_inside(true, start + Duration::from_secs(3)));
        assert!(!activity.can_regroup(start + Duration::from_secs(10)));
        assert!(activity.set_inside(false, start + Duration::from_secs(11)));
        assert!(!activity.can_regroup(start + Duration::from_secs(12)));
        assert!(activity.can_regroup(start + Duration::from_secs(13)));
    }

    #[test]
    fn workspace_labels_and_suffixes_share_agent_formatting() {
        let mut workspace = task("t7", "");
        workspace.title = "Build".into();
        workspace.status = "draft".into();
        workspace.agent = Some("shell".into());
        assert_eq!(workspace_metadata(&workspace), "Build · shell");
        assert_eq!(workspace_description(&workspace), "Build, Draft");
        assert_eq!(workspace_metadata(&workspace), "Build · shell");
        workspace.agent = None;
        assert_eq!(workspace_metadata(&workspace), "Build · no agent");
    }

    #[test]
    fn profiles_approval_and_short_names_keep_details_accessible() {
        let mut workspace = task("t3", "");
        workspace.title = "Resume test".into();
        workspace.agent = Some("smith".into());
        workspace.profile = Some("visual".into());
        workspace.approval = "yolo".into();
        workspace.branch = Some("treadle/settings-zed".into());
        workspace.workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
        workspace.workspace_status.detail = "Choose a review profile.".into();
        assert_eq!(workspace_name(&workspace), "settings-zed");
        assert!(workspace_description(&workspace).contains("Resume test"));
        assert!(workspace_description(&workspace).contains("Held"));
        assert!(!workspace_description(&workspace).contains("yolo"));
        for activity in [Activity::Quiet, Activity::NeedsYou, Activity::Working] {
            assert_eq!(workspace_tooltip(&workspace, activity), "settings-zed (t3)");
        }
        workspace.label = Some("Settings polish".into());
        assert_eq!(workspace_name(&workspace), "Settings polish");
        assert!(workspace_description(&workspace).contains("Resume test"));
        assert_eq!(
            workspace_metadata(&workspace),
            "treadle/settings-zed · smith:visual"
        );
    }
}
