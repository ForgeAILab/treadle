use super::*;
use gpui_cn::MenuItem;

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{
        TestAppContext,
        base::Root,
        test::{TestQueryExt as _, TestWindowExt as _},
    };
    struct Host(Entity<Project>);
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                let pane = view.panes.panes()[0].clone();
                div()
                    .flex()
                    .child(div().w(px(250.)).child(view.project_tree(window, cx)))
                    .child(div().h(px(TAB_HEIGHT)).child(view.run_controls(&pane, cx)))
            })
        }
    }
    #[gpui_kit::test]
    fn shell_rows_focus_tabs_and_run_controls_follow_config_and_process_state(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::workbench::init(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(500.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                Project::new(
                    Endpoint::parse("http://127.0.0.1:9").unwrap(),
                    None,
                    None,
                    window,
                    cx,
                )
            });
            view.update(cx, |view, cx| {
                let mut state = crate::ui::test_support::state(vec![], vec![]);
                state.root.title = "Default".into();
                state.root.shells = vec![daemon::ShellInfo {
                    id: "root.1".into(),
                    task: "root".into(),
                    title: "zsh".into(),
                    running: true,
                    ..Default::default()
                }];
                view.state = Some(state);
                view.managed = true;
                view.presented = false;
                view.sync_workspace_ui(cx);
                view.sync_panes(cx);
                view.project_open = true;
                view.workspace_ui.select("root");
            });
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Host(view.clone())
            });
            project = Some(view);
            Root::new(host, window, cx)
        });
        let view = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("run-1").is_none());
            assert!(
                window
                    .try_find_by_label("Shell zsh in Default, running")
                    .is_some()
            );
            window.click("workspace-shell-root.1", cx);
            assert_eq!(view.read(cx).panes.active().unwrap().id, "root.1");
            view.update(cx, |view, cx| {
                view.state.as_mut().unwrap().run_command = Some("npm run dev".into());
                cx.notify();
            });
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find_by_label("Run app").is_some());
            view.update(cx, |view, cx| {
                let tab = view
                    .tabs
                    .get_mut("root")
                    .unwrap()
                    .get_mut("root.1")
                    .unwrap();
                tab.is_run = true;
                tab.status = "working".into();
                tab.exited = false;
                cx.notify();
            });
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find_by_label("Stop app").is_some());
            window.right_click("workspace-shell-root.1", cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find_by_label("Rename").is_some());
        })
        .unwrap();
    }
}

impl Project {
    pub(super) fn run_controls(
        &self,
        pane: &crate::panes::Pane,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let command = self
            .state
            .as_ref()
            .and_then(|state| state.run_command.as_deref())
            .filter(|command| !command.trim().is_empty());
        let Some(_command) = command else {
            return div().into_any_element();
        };
        let workspace = pane
            .active
            .as_ref()
            .map(|tab| tab.workspace.clone())
            .or_else(|| pane.empty_workspace.clone())
            .unwrap_or_else(|| self.selected.clone());
        let run = self
            .tabs
            .get(&workspace)
            .and_then(|tabs| tabs.tabs.iter().find(|tab| tab.is_run));
        let running = run.is_some_and(|tab| !tab.exited && tab.status == "working");
        let pane_id = pane.id;
        let task = workspace.clone();
        let owner = cx.weak_entity();
        div()
            .h_full()
            .flex()
            .items_center()
            .child(
                Button::new(SharedString::from(format!("run-{pane_id}")))
                    .ghost()
                    .w(px(ROW))
                    .h(px(ROW))
                    .p_0()
                    .icon(icon(if running {
                        IconName::Square
                    } else {
                        IconName::Play
                    }))
                    .accessibility_label(if running { "Stop app" } else { "Run app" })
                    .tooltip(if running { "Stop app" } else { "Run app" })
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.run_workspace(
                            &task,
                            if running { "stop" } else { "start" },
                            pane_id,
                            window,
                            cx,
                        )
                    }))
                    .disabled(self.run_pending.contains(&workspace)),
            )
            .child(
                DropdownMenu::new(
                    SharedString::from(format!("run-menu-{pane_id}")),
                    self.pane_menus
                        .get(&pane_id)
                        .map(|menus| &menus.2)
                        .unwrap_or(&self.tab_menu),
                )
                .trigger(tab_bar_trigger(
                    "run-options",
                    IconName::ChevronDown,
                    "Run commands",
                    &self.icon_tooltips,
                ))
                .items(move |_, cx| {
                    owner
                        .upgrade()
                        .map(|view| view.read(cx).run_items(&workspace, pane_id, owner.clone()))
                        .unwrap_or_default()
                }),
            )
            .into_any_element()
    }

    fn run_items(
        &self,
        workspace: &str,
        pane: crate::panes::PaneId,
        owner: WeakEntity<Project>,
    ) -> Vec<MenuEntry> {
        let restart = owner.clone();
        let task = workspace.to_string();
        let run = self
            .tabs
            .get(workspace)
            .and_then(|tabs| tabs.tabs.iter().find(|tab| tab.is_run));
        let id = run.map(|tab| tab.id.clone());
        let mut items = vec![
            MenuItem::new("run-restart", "Restart")
                .disabled(self.run_pending.contains(workspace))
                .on_select(move |window, cx| {
                    let _ = restart.update(cx, |view, cx| {
                        view.run_workspace(&task, "restart", pane, window, cx)
                    });
                })
                .into(),
            MenuItem::new("run-show", "Show Run tab")
                .disabled(id.is_none())
                .on_select(move |window, cx| {
                    if let Some(id) = &id {
                        let _ = owner.update(cx, |view, cx| view.select_tab(id, window, cx));
                    }
                })
                .into(),
        ];
        if let Some(command) = self
            .state
            .as_ref()
            .and_then(|state| state.run_command.as_deref())
        {
            items.insert(
                0,
                MenuEntry::label(crate::short_text::clip(
                    command,
                    crate::short_text::Limit::Menu,
                )),
            );
        }
        if let Some(run) = run {
            items.extend(port_chips::menu_items(&run.ports));
        }
        items
    }

    fn run_workspace(
        &mut self,
        workspace: &str,
        action: &str,
        pane: crate::panes::PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.run_pending.insert(workspace.to_string()) {
            return;
        }
        self.command_error = None;
        let task = workspace.to_string();
        let action = action.to_string();
        let viewport = self.focused_terminal_size(window, cx);
        let updates = daemon::mutate_at_size(
            self.endpoint.clone(),
            daemon::Mutation::Run {
                task: task.clone(),
                action: action.clone(),
            },
            viewport,
        );
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.run_pending.remove(&task);
                    match result {
                        Ok(daemon::MutationResult::Shell(shell)) => {
                            if action != "stop" {
                                view.terminals.remove(&shell.id);
                                view.shell_visibility.remove(&shell.id);
                            }
                            if let Some(workspace) = view.state.as_mut().and_then(|state| {
                                if task == "root" {
                                    Some(&mut state.root)
                                } else {
                                    state.tasks.iter_mut().find(|t| t.id == task)
                                }
                            }) {
                                workspace.shells.retain(|s| s.id != shell.id);
                                workspace.shells.push(shell.clone());
                            }
                            view.tabs.entry(task.clone()).or_default().add_shell(&shell);
                            view.sync_workspace_ui(cx);
                            if action != "stop" {
                                view.panes.focus(pane);
                                view.select(&task, window, cx);
                                view.select_tab(&shell.id, window, cx);
                            }
                            view.refresh(window, cx);
                        }
                        Err(error) => view.command_error = Some(error),
                        _ => {}
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
