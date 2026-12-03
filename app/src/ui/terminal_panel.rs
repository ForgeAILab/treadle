use super::*;

#[cfg(test)]
#[path = "terminal_panel_shell_tests.rs"]
mod shell_tests;

#[cfg(test)]
#[path = "terminal_panel_dim_tests.rs"]
mod dim_tests;

impl Project {
    fn tab_bar(&self, pane: &crate::panes::Pane, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self
            .tab_scroll
            .get(&format!("pane-{}", pane.id))
            .cloned()
            .unwrap_or_default();
        let tabs: Vec<_> = pane
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| {
                Some((index, self.tabs.get(&tab.workspace)?.get(&tab.id).cloned()?))
            })
            .collect();
        let selected = pane.active.as_ref().map(|tab| tab.id.clone());
        let pane_id = pane.id;
        let count = tabs.len();
        let owner = cx.weak_entity();
        let edges = super::pane_ui::StripEdges::default();
        let strip = div()
            .id(SharedString::from(format!("pane-tabs-{pane_id}")))
            .h(px(TAB_HEIGHT))
            .flex_none()
            .flex()
            .bg(rgb(TAB_BAR))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "terminal-tab-scroll-{}",
                        pane_id
                    )))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        gpui_kit::base::Tabs::new(SharedString::from(format!(
                            "workspace-tabs-{}",
                            pane_id
                        )))
                        .h_full()
                        .w_full()
                        .min_w_0()
                        .overflow_x_scroll()
                        .track_scroll(&scroll)
                        .flex()
                        .children(
                            tabs.into_iter()
                                .enumerate()
                                .map(|(position, (index, tab))| {
                                    // Agent-aware tabs and menus are isolated from tab-bar chrome.
                                    let tab = self.workspace_tab(
                                        position,
                                        count,
                                        tab,
                                        selected.as_deref(),
                                        cx,
                                    );
                                    self.strip_tab(
                                        pane_id,
                                        index,
                                        position == 0,
                                        tab,
                                        &edges,
                                        &owner,
                                        cx,
                                    )
                                }),
                        ),
                    ),
            )
            .capture_any_mouse_down(
                cx.listener(move |view, _, window, cx| view.focus_pane(pane_id, window, cx)),
            )
            .child(self.run_controls(pane, cx))
            .child(self.new_terminal_menu(pane_id, cx))
            .child(
                DropdownMenu::new(
                    SharedString::from(format!("terminal-commands-{pane_id}")),
                    self.pane_menus
                        .get(&pane_id)
                        .map(|menus| &menus.1)
                        .unwrap_or(&self.tab_menu),
                )
                .trigger(tab_bar_trigger(
                    "terminal-menu",
                    IconName::ChevronDown,
                    "Terminal commands",
                    &self.icon_tooltips,
                ))
                .items(move |_, cx| {
                    owner
                        .upgrade()
                        .map(|view| view.read(cx).tab_menu_items(owner.clone()))
                        .unwrap_or_default()
                }),
            );
        self.track_strip_drag(strip, pane_id, edges, cx)
    }

    pub(super) fn terminal_pane(
        &self,
        pane: &crate::panes::Pane,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workspace = pane
            .active
            .as_ref()
            .map(|tab| tab.workspace.as_str())
            .or(pane.empty_workspace.as_deref())
            .unwrap_or(&self.selected);
        if let Some(diff) = pane
            .active
            .as_ref()
            .and_then(|tab| self.diff_tabs.get(&tab.id))
        {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(div().flex_1().min_h_0().child(diff.clone()))
                .into_any_element();
        }
        if let Some(tab) = pane.active.as_ref().filter(|tab| {
            self.tabs
                .get(&tab.workspace)
                .and_then(|tabs| tabs.get(&tab.id))
                .is_some_and(|tab| tab.kind == TabKind::Overlap)
        }) {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(self.overlap_panel(&tab.id))
                .into_any_element();
        }
        if pane
            .active
            .as_ref()
            .and_then(|tab| self.tabs.get(&tab.workspace)?.get(&tab.id))
            .is_some_and(|tab| tab.kind == TabKind::Report)
        {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(self.report_panel(workspace, cx))
                .into_any_element();
        }
        if let Some(tab) = pane
            .active
            .as_ref()
            .filter(|tab| self.plan_reviews.contains_key(&tab.id))
        {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(self.plan_review_panel(&tab.id, cx))
                .into_any_element();
        }
        if let Some(spec) = pane
            .active
            .as_ref()
            .and_then(|tab| self.spec_tabs.get(&tab.id))
        {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(div().flex_1().min_h_0().child(spec.clone()))
                .into_any_element();
        }
        if let Some(viewer) = pane.active.as_ref().and_then(|tab| self.files.get(&tab.id)) {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(div().flex_1().min_h_0().child(viewer.clone()))
                .into_any_element();
        }
        if let Some(viewer) = pane
            .active
            .as_ref()
            .and_then(|tab| self.memory_notes.get(&tab.id))
        {
            return div()
                .w(pane_size.width)
                .h(pane_size.height + px(TAB_HEIGHT))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(self.tab_bar(pane, cx))
                .child(div().flex_1().min_h_0().child(viewer.clone()))
                .into_any_element();
        }
        let hibernated = self
            .state
            .as_ref()
            .and_then(|state| {
                pane.active
                    .as_ref()
                    .and_then(|tab| self.tabs.get(&tab.workspace)?.get(&tab.id))
                    .filter(|tab| tab.kind == TabKind::Agent)
                    .and_then(|tab| state.workspace(&tab.id))
            })
            .is_some_and(|task| {
                task.paused
                    || task.status == "hibernated"
                    || self
                        .terminals
                        .get(&task.id)
                        .and_then(|s| s.wake_input.as_ref())
                        .is_some_and(|input| input.read(cx).banner_visible())
            })
            && pane
                .active
                .as_ref()
                .and_then(|tab| self.tabs.get(&tab.workspace)?.get(&tab.id))
                .is_some_and(|tab| tab.kind == TabKind::Agent);
        let session = pane
            .active
            .as_ref()
            .and_then(|tab| self.terminals.get(&tab.id));
        let shell_status = pane
            .active
            .as_ref()
            .and_then(|tab| self.tabs.get(&tab.workspace)?.get(&tab.id))
            .filter(|tab| tab.kind == TabKind::Shell)
            .and_then(|tab| {
                let observed = self
                    .state
                    .as_ref()
                    .and_then(|state| state.workspace(workspace))
                    .and_then(|task| task.shells.iter().find(|shell| shell.id == tab.id))
                    .and_then(|shell| shell.terminal_status.as_deref());
                if let Some(status) = crate::terminal_pane::hosted_shell_status(observed) {
                    return Some(status);
                }
                crate::terminal_pane::shell_status(
                    session.map(|session| session.terminal.read(cx).status()),
                    tab.exited,
                )
            });
        let terminal_size = size(
            pane_size.width,
            (pane_size.height
                - px(if hibernated || shell_status.is_some() {
                    ROW
                } else {
                    0.
                }))
            .max(px(1.)),
        );
        let terminal_id = pane
            .active
            .as_ref()
            .map(|tab| tab.id.clone())
            .unwrap_or_else(|| workspace.into());
        let wake_id = pane
            .active
            .as_ref()
            .map(|tab| tab.id.clone())
            .unwrap_or_else(|| workspace.into());
        let empty_page = self.shows_empty_page(pane.active.as_ref(), workspace);
        let link_id = terminal_id.clone();
        let close_shell_id = terminal_id.clone();
        let reopen_shell_id = terminal_id.clone();
        let closed_run = pane
            .active
            .as_ref()
            .and_then(|tab| self.tabs.get(&tab.workspace)?.get(&tab.id))
            .is_some_and(|tab| tab.is_run);
        let reopen_workspace = workspace.to_owned();
        div()
            .relative()
            .w(pane_size.width)
            .h(pane_size.height + px(TAB_HEIGHT))
            .flex_none()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .child(self.tab_bar(pane, cx))
            .when_some(shell_status, |center, status| {
                center.child(
                    div()
                        .id(SharedString::from(format!("shell-status-{}", pane.id)))
                        .test_support()
                        .role(Role::Group)
                        .aria_label(status)
                        .h(px(ROW))
                        .flex_none()
                        .px(px(SPACE_2))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .bg(rgb(PANEL))
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .child(status)
                        .child(div().flex_1())
                        .child(
                            Button::new("close-shell-view")
                                .ghost()
                                .label("Close")
                                .h(px(CONTROL))
                                .text_size(px(SMALL_TEXT))
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.close_tab(&close_shell_id, window, cx)
                                })),
                        )
                        .child(
                            Button::new("reopen-shell-view")
                                .outline()
                                .label(if self.pending_shells.contains(workspace) {
                                    "Opening…"
                                } else {
                                    if closed_run { "Start run" } else { "Reopen" }
                                })
                                .disabled(
                                    self.pending_shells.contains(workspace)
                                        || shell_status == Some("Lost control of terminal"),
                                )
                                .accessibility_label(if closed_run {
                                    "Start the closed Run tab"
                                } else if shell_status
                                    == Some("Closed when idle while disconnected")
                                {
                                    "Start a new shell for this closed tab"
                                } else {
                                    "Reopen"
                                })
                                .h(px(CONTROL))
                                .px(px(SPACE_2))
                                .text_size(px(SMALL_TEXT))
                                .text_color(rgb(TEXT))
                                .bg(rgb(HOVER))
                                .border_color(rgb(BORDER))
                                .rounded(px(ROW_RADIUS))
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    if closed_run {
                                        view.task_command(
                                            daemon::Mutation::Run {
                                                task: reopen_workspace.clone(),
                                                action: "start".into(),
                                            },
                                            window,
                                            cx,
                                        );
                                    } else {
                                        if shell_status
                                            == Some("Closed when idle while disconnected")
                                            && let Some(tab) = view
                                                .tabs
                                                .get_mut(&reopen_workspace)
                                                .and_then(|tabs| tabs.get_mut(&reopen_shell_id))
                                        {
                                            tab.exited = true;
                                        }
                                        view.reopen_shell(&reopen_shell_id, window, cx);
                                    }
                                })),
                        ),
                )
            })
            .when(hibernated, |center| {
                center.child(
                    div()
                        .id(SharedString::from(format!("agent-status-{}", pane.id)))
                        .test_support()
                        .h(px(ROW))
                        .flex_none()
                        .px(px(SPACE_2))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .bg(rgb(PANEL))
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .child(icon(IconName::Moon))
                        .child(
                            session
                                .and_then(|s| s.wake_input.as_ref())
                                .map(|input| input.read(cx).banner())
                                .unwrap_or_else(|| "Hibernated".into()),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("wake-workspace")
                                .outline()
                                .label("Wake")
                                .disabled(
                                    session
                                        .and_then(|s| s.wake_input.as_ref())
                                        .is_some_and(|input| input.read(cx).waking()),
                                )
                                .h(px(CONTROL))
                                .px(px(SPACE_2))
                                .text_size(px(SMALL_TEXT))
                                .text_color(rgb(TEXT))
                                .bg(rgb(HOVER))
                                .border_color(rgb(BORDER))
                                .rounded(px(ROW_RADIUS))
                                .accessibility_label("Wake hibernated workspace")
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.task_command(
                                        daemon::Mutation::Wake {
                                            task: wake_id.clone(),
                                        },
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                )
            })
            .child(
                div()
                    .h(terminal_size.height)
                    .flex_none()
                    .min_w_0()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .capture_any_mouse_down(cx.listener(
                        move |view, event: &MouseDownEvent, window, cx| {
                            if event.button == MouseButton::Left
                                && event.modifiers.platform
                                && view.terminal_path_click(&link_id, event.position, window, cx)
                            {
                                cx.stop_propagation();
                                window.prevent_default();
                            }
                        },
                    ))
                    .when_some(session, |pane, session| {
                        pane.child(session.element(
                            format!("terminal-{terminal_id}"),
                            Some(terminal_size),
                            cx,
                        ))
                    })
                    .when(session.is_none(), |pane| {
                        if empty_page {
                            return pane.child(self.empty_workspace(
                                workspace,
                                pane_size.width,
                                cx,
                            ));
                        }
                        // A saved shell says it has no output; otherwise the
                        // pane shows the spinner while its session is on its
                        // way, and New shell once a board can take one.
                        let saved = shell_status.is_some();
                        let loading = !saved && self.awaiting_server();
                        let new_shell = (saved || self.state.is_some()).then(|| {
                            Button::new("empty-new-shell")
                                .label("New shell")
                                .disabled(self.pending_shells.contains(&self.selected))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.new_shell(view.selected.clone(), window, cx)
                                }))
                        });
                        pane.child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_col()
                                .gap(px(SPACE_2))
                                .text_color(rgb(MUTED))
                                .when(saved, |pane| pane.child("No saved output."))
                                .when(loading, |pane| {
                                    pane.child(super::skeleton::spinner("pane-loading", cx))
                                })
                                .children(new_shell),
                        )
                    }),
            )
            .into_any_element()
    }
}
