use super::*;
use crate::tab_actions::{self, ClosePlan, CloseScope, CloseState};
use crate::workspaces;
use gpui_cn::{Dialog, Input, InputEvent, InputState, MenuItem};
#[cfg(test)]
mod bulk_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod rename_tests;

#[derive(Clone)]
pub(super) struct BulkCloseWarning {
    pub(super) anchor: String,
    targets: Vec<crate::panes::Tab>,
    message: String,
}

#[cfg(test)]
mod tests {
    use super::{Endpoint, InputEvent, Project};
    use gpui_kit::{AppContext, Context, Entity, IntoElement, Render, TestAppContext, Window, div};
    use std::{
        io::{Read, Write},
        time::{Duration, Instant},
    };

    struct Host(Entity<Project>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn agent_tab_menus_keep_close_move_path_and_hibernate_groups(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            let endpoint = Endpoint::unix("/private/tmp/t440-tab-menu-not-running.sock");
            crate::workbench::init(endpoint.clone(), cx);
            cx.open_window(Default::default(), |window, cx| {
                let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
                cx.new(|_| Host(project))
            })
            .unwrap()
        });
        for review_enabled in [None, Some(true), Some(false)] {
            for (status, action) in [("working", "Hibernate"), ("hibernated", "Wake")] {
                window
                    .update(cx, |host, _, cx| {
                        host.0.update(cx, |view, cx| {
                            let task = crate::daemon::TaskInfo {
                                id: "t1".into(),
                                agent: Some("codex".into()),
                                status: status.into(),
                                has_terminal: true,
                                session: Some(crate::daemon::AgentSession {
                                    agent: "codex".into(),
                                    id: "s1".into(),
                                }),
                                review_enabled,
                                ..Default::default()
                            };
                            view.tabs
                                .entry("t1".into())
                                .or_default()
                                .sync_agents(&[&task]);
                            view.panes.show(crate::panes::Tab {
                                workspace: "t1".into(),
                                id: "t1".into(),
                            });
                            view.state =
                                Some(super::super::test_support::state(vec![], vec![task]));
                            let entries = view.tab_context_items("t1", cx.entity().downgrade(), cx);
                            assert!(entries.iter().any(|entry| matches!(
                                entry,
                                gpui_cn::MenuEntry::Item(item)
                                    if item.label() == action && !item.is_disabled()
                            )));
                            let labels = entries
                                .into_iter()
                                .map(|entry| match entry {
                                    gpui_cn::MenuEntry::Item(item) => item.label().to_string(),
                                    gpui_cn::MenuEntry::Separator => "|".into(),
                                    _ => panic!("unexpected agent tab menu entry"),
                                })
                                .collect::<Vec<_>>();
                            assert_eq!(
                                labels,
                                [
                                    "Close",
                                    "Close Others",
                                    "Close to the Right",
                                    "Close All in This Pane",
                                    "|",
                                    "Move Left",
                                    "Move Right",
                                    "Move to New Pane Right",
                                    "Move to New Pane Down",
                                    "|",
                                    "Copy Working Directory",
                                    "Reveal in Finder",
                                    action,
                                ],
                                "{status}, review {review_enabled:?}"
                            );
                        });
                    })
                    .unwrap();
            }
        }
    }

    #[gpui_kit::test]
    fn rename_enter_validates_the_field_and_updates_the_tab_after_the_daemon_response(
        cx: &mut TestAppContext,
    ) {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(crate::test_wait::LIMIT))
                .unwrap();
            let mut data = Vec::new();
            loop {
                let mut chunk = [0; 1024];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                data.extend_from_slice(&chunk[..n]);
                if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&data[..end]);
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.split_once(':')
                                .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                                .map(|(_, value)| value.trim().parse().unwrap())
                        })
                        .unwrap();
                    if data.len() >= end + 4 + length {
                        assert!(headers.starts_with("PATCH /api/shells/workspace.1 "));
                        let body: serde_json::Value =
                            serde_json::from_slice(&data[end + 4..end + 4 + length]).unwrap();
                        assert_eq!(body, serde_json::json!({"title":"Build logs"}));
                        break;
                    }
                }
            }
            let body =
                r#"{"id":"workspace.1","task":"workspace","title":"Build logs","cwd":"/fixture"}"#;
            write!(
                socket,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        cx.background_executor.allow_parking();
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            let disconnected = Endpoint::unix("/tmp/treadle-disconnected-9.sock");
            crate::workbench::init(disconnected.clone(), cx);
            cx.open_window(Default::default(), |window, cx| {
                let project = cx.new(|cx| Project::new(disconnected, None, None, window, cx));
                cx.new(|_| Host(project))
            })
            .unwrap()
        });
        window
            .update(cx, |host, window, cx| {
                host.0.update(cx, |view, cx| {
                    view.endpoint = endpoint;
                    view.tabs.entry("workspace".into()).or_default().add_shell(
                        &crate::daemon::ShellInfo {
                            id: "workspace.1".into(),
                            task: "workspace".into(),
                            title: "Shell 1".into(),
                            cwd: "/fixture".into(),
                            ..Default::default()
                        },
                    );
                    view.panes.show(crate::panes::Tab {
                        workspace: "workspace".into(),
                        id: "workspace.1".into(),
                    });
                    let other = crate::panes::Tab {
                        workspace: "workspace".into(),
                        id: "workspace.2".into(),
                    };
                    view.panes.show(other.clone());
                    view.panes.move_tab(&other, 1, crate::panes::Zone::Right);
                    view.panes.focus(1);
                    view.begin_shell_rename("workspace.1", window, cx);
                    let input = view.rename_shell.as_ref().unwrap().input.clone();
                    assert_eq!(input.read(cx).value().as_ref(), "Shell 1");
                    input.update(cx, |input, cx| {
                        input.set_value("  ", window, cx);
                        cx.emit(InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        });
                    });
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |host, window, cx| {
                host.0.update(cx, |view, cx| {
                    let rename = view.rename_shell.as_ref().unwrap();
                    assert!(
                        rename
                            .error
                            .as_ref()
                            .unwrap()
                            .contains("Enter a shell name")
                    );
                    assert!(!rename.pending);
                    let focused = view.panes.focused;
                    let other = view
                        .panes
                        .panes()
                        .iter()
                        .find(|pane| pane.id != focused)
                        .unwrap()
                        .id;
                    view.focus_pane(other, window, cx);
                    assert_eq!(view.panes.focused, focused);
                    let input = view.rename_shell.as_ref().unwrap().input.clone();
                    input.update(cx, |input, cx| {
                        input.set_value("  Build logs  ", window, cx);
                        cx.emit(InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        });
                    });
                });
            })
            .unwrap();
        let deadline = crate::test_wait::deadline();
        loop {
            cx.run_until_parked();
            if window
                .update(cx, |host, _, cx| host.0.read(cx).rename_shell.is_none())
                .unwrap()
            {
                break;
            }
            assert!(Instant::now() < deadline, "rename did not complete");
            std::thread::sleep(Duration::from_millis(5));
        }
        window
            .update(cx, |host, _, cx| {
                assert_eq!(
                    host.0.read(cx).tabs["workspace"]
                        .get("workspace.1")
                        .unwrap()
                        .title,
                    "Build logs"
                )
            })
            .unwrap();
        server.join().unwrap();
    }
}
pub(super) struct RenameShell {
    id: String,
    input: Entity<InputState>,
    pending: bool,
    error: Option<String>,
}

impl Project {
    fn tab_close_state(&self, tab: &crate::panes::Tab) -> CloseState {
        self.tabs
            .get(&tab.workspace)
            .and_then(|tabs| tabs.get(&tab.id))
            .map(|tab| {
                tab_actions::close_state(
                    tab,
                    self.state
                        .as_ref()
                        .and_then(|state| state.workspace(&tab.id)),
                )
            })
            .unwrap_or(CloseState::Closing)
    }

    fn tab_close_plan(&self, id: &str, scope: CloseScope) -> ClosePlan {
        self.panes
            .panes()
            .into_iter()
            .find(|pane| pane.tabs.iter().any(|tab| tab.id == id))
            .map(|pane| tab_actions::plan(pane, id, scope, |tab| self.tab_close_state(tab)))
            .unwrap_or_default()
    }

    fn close_pane_tabs(
        &mut self,
        id: &str,
        scope: CloseScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plan = self.tab_close_plan(id, scope);
        self.bulk_close = None;
        if plan.active.is_empty() {
            self.execute_bulk_close(plan.close, false, window, cx);
        } else {
            let mut names: Vec<_> = plan
                .active
                .iter()
                .take(3)
                .map(|tab| {
                    let task = self
                        .state
                        .as_ref()
                        .and_then(|state| state.workspace(&tab.id));
                    let workspace = self
                        .state
                        .as_ref()
                        .and_then(|state| state.workspace(&tab.workspace))
                        .map(workspace_name)
                        .unwrap_or_else(|| tab.workspace.clone());
                    format!(
                        "{} · {workspace}",
                        task.map(workspaces::agent_label).unwrap_or("Agent")
                    )
                })
                .collect();
            if plan.active.len() > 3 {
                names.push(format!("+{} more", plan.active.len() - 3));
            }
            let count = plan.close.len() + plan.active.len();
            let message = format!(
                "Close {count} {}? {} {} still working: {}. Closing stops {}.",
                if count == 1 { "tab" } else { "tabs" },
                plan.active.len(),
                if plan.active.len() == 1 {
                    "agent is"
                } else {
                    "agents are"
                },
                names.join(", "),
                if plan.active.len() == 1 { "it" } else { "them" }
            );
            self.bulk_close = Some(BulkCloseWarning {
                anchor: id.into(),
                targets: plan.close.into_iter().chain(plan.active).collect(),
                message,
            });
            dismiss_tooltips(window, cx);
            cx.notify();
        }
    }

    fn execute_bulk_close(
        &mut self,
        targets: Vec<crate::panes::Tab>,
        stop_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for tab in targets {
            match self.tab_close_state(&tab) {
                CloseState::Closing => continue,
                CloseState::ActiveAgent if stop_active => {
                    self.task_command(daemon::Mutation::Stop { task: tab.id }, window, cx);
                    continue;
                }
                CloseState::ActiveAgent => continue,
                CloseState::Allowed => {}
            }
            if self
                .tabs
                .get(&tab.workspace)
                .and_then(|tabs| tabs.get(&tab.id))
                .is_some_and(|tab| tab.kind == TabKind::Agent)
            {
                self.task_command(
                    daemon::Mutation::CloseInactiveAgent { task: tab.id },
                    window,
                    cx,
                );
            } else {
                self.close_tab(&tab.id, window, cx);
            }
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn cancel_bulk_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bulk_close = None;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn confirm_bulk_close(
        &mut self,
        stop_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(warning) = self.bulk_close.take() {
            self.execute_bulk_close(warning.targets, stop_active, window, cx);
        }
    }

    pub(super) fn bulk_close_confirmation(
        &self,
        id: &str,
        tab: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(warning) = self
            .bulk_close
            .as_ref()
            .filter(|warning| warning.anchor == id)
            .cloned()
        else {
            return tab;
        };
        let owner = cx.weak_entity();
        let cancel = owner.clone();
        let keep = owner.clone();
        let stop = owner.clone();
        workspace_ui::fill_tab(gpui_kit::base::Popover::new(SharedString::from(format!(
            "bulk-close-{id}"
        ))))
        .open(true)
        .offset(px(SPACE_1))
        .trigger_with(move |_, _, _| tab)
        .on_open_change(move |open, window, cx| {
            if !open {
                let _ = owner.update(cx, |view, cx| view.cancel_bulk_close(window, cx));
            }
        })
        .content(move |_, _, _| {
            div()
                .w(px(360.))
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
                .child(
                    div()
                        .id("bulk-close-message")
                        .role(Role::Label)
                        .aria_label(warning.message.clone())
                        .whitespace_normal()
                        .child(warning.message),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(SPACE_2))
                        .child(
                            Button::new("bulk-close-cancel")
                                .ghost()
                                .label("Cancel")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = cancel
                                        .update(cx, |view, cx| view.cancel_bulk_close(window, cx));
                                }),
                        )
                        .child(
                            Button::new("bulk-close-keep")
                                .ghost()
                                .label("Keep agents")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = keep.update(cx, |view, cx| {
                                        view.confirm_bulk_close(false, window, cx)
                                    });
                                }),
                        )
                        .child(
                            Button::new("bulk-close-stop")
                                .primary()
                                .label("Stop and close")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = stop.update(cx, |view, cx| {
                                        view.confirm_bulk_close(true, window, cx)
                                    });
                                }),
                        ),
                )
        })
        .into_any_element()
    }

    pub(super) fn tab_context_items(
        &self,
        id: &str,
        owner: WeakEntity<Project>,
        cx: &App,
    ) -> Vec<MenuEntry> {
        let Some(tab) = self.tabs.values().find_map(|tabs| tabs.get(id)).cloned() else {
            return Vec::new();
        };
        let close_owner = owner.clone();
        let close_id = id.to_owned();
        let mut items = vec![
            MenuItem::new("tab-close", "Close")
                .disabled(tab.closing)
                .render(|_, _, _| {
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_3))
                        .child("Close")
                        .child(div().text_color(rgb(MUTED)).child("⌘W"))
                })
                .on_select(move |window, cx| {
                    let _ =
                        close_owner.update(cx, |view, cx| view.close_tab(&close_id, window, cx));
                })
                .into(),
        ];
        if tab.pinned() {
            items.clear();
        }
        for (key, label, scope) in [
            ("tab-close-others", "Close Others", CloseScope::Others),
            ("tab-close-right", "Close to the Right", CloseScope::Right),
            ("tab-close-all", "Close All in This Pane", CloseScope::All),
        ] {
            let plan = self.tab_close_plan(id, scope);
            let owner = owner.clone();
            let id = id.to_owned();
            let item =
                MenuItem::new(key, label).disabled(plan.close.is_empty() && plan.active.is_empty());
            items.push(
                item.on_select(move |window, cx| {
                    let _ =
                        owner.update(cx, |view, cx| view.close_pane_tabs(&id, scope, window, cx));
                })
                .into(),
            );
        }
        items.push(MenuEntry::Separator);
        items.extend(self.tab_order_items(id, owner.clone()));
        items.extend(self.tab_move_items(id, owner.clone()));
        items.push(MenuEntry::Separator);
        if tab.kind == TabKind::Spec {
            if let Some(spec) = self.spec_tabs.get(id) {
                let path = spec.read(cx).path();
                items.extend(crate::file_viewer::path_actions::menu_items(
                    path.clone(),
                    path,
                ));
            }
            return items;
        }
        if tab.kind == TabKind::Plan {
            let path = self
                .plan_reviews
                .get(id)
                .and_then(plan_review::Review::selected_path);
            let disabled = path.is_none();
            let path = path.unwrap_or_default();
            items.extend(
                crate::file_viewer::path_actions::menu_items(path.clone(), path)
                    .into_iter()
                    .map(|entry| match entry {
                        MenuEntry::Item(item) => item.disabled(disabled).into(),
                        entry => entry,
                    }),
            );
            return items;
        }
        if matches!(tab.kind, TabKind::Report | TabKind::Overlap) {
            return items;
        }
        if tab.kind == TabKind::Diff {
            if let Some(diff) = self.diff_tabs.get(id) {
                let path = diff.read(cx).disk_path().to_path_buf();
                items.extend(crate::file_viewer::path_actions::menu_items(
                    path.clone(),
                    path,
                ));
            }
            return items;
        }
        if tab.kind == TabKind::File {
            if let Some(viewer) = self.files.get(id) {
                items.extend(crate::file_viewer::path_actions::menu_items(
                    viewer.read(cx).path.clone(),
                    viewer.read(cx).disk_path().to_path_buf(),
                ));
                if crate::image_viewer::format(std::path::Path::new(&tab.title)).is_some() {
                    let copy = viewer.downgrade();
                    items.push(
                        MenuItem::new("tab-copy-image", "Copy image")
                            .on_select(move |_, cx| {
                                if let Some(viewer) = copy.upgrade()
                                    && let Some(image) = viewer.read(cx).image.clone()
                                {
                                    image.update(cx, |image, cx| image.copy_image(cx));
                                }
                            })
                            .into(),
                    );
                    let preview = viewer.downgrade();
                    items.push(
                        MenuItem::new("tab-preview", "Open in Preview")
                            .on_select(move |_, cx| {
                                if let Some(viewer) = preview.upgrade() {
                                    let path = viewer.read(cx).disk_path().to_path_buf();
                                    let _ = std::process::Command::new("open")
                                        .args(["-a", "Preview"])
                                        .arg(path)
                                        .spawn();
                                }
                            })
                            .into(),
                    );
                } else {
                    let wrap = viewer.downgrade();
                    items.push(
                        MenuItem::new("tab-file-wrap", "Toggle Word Wrap")
                            .on_select(move |window, cx| {
                                let _ = wrap.update(cx, |view, cx| view.toggle_wrap(window, cx));
                            })
                            .into(),
                    );
                    if crate::file_viewer::language(std::path::Path::new(&tab.title)) == "markdown"
                    {
                        let preview = viewer.downgrade();
                        items.push(
                            MenuItem::new("tab-file-preview", "Toggle Markdown Preview")
                                .on_select(move |window, cx| {
                                    let _ = preview
                                        .update(cx, |view, cx| view.toggle_preview(window, cx));
                                })
                                .into(),
                        );
                    }
                }
            }
            return items;
        }
        if tab.kind == TabKind::Shell {
            if let Some(session) = self.terminals.get(id) {
                let title = session.terminal.read(cx).title();
                if !title.is_empty()
                    && title != tab.title.as_str()
                    && !tab.title.starts_with("Shell ")
                {
                    items.insert(
                        0,
                        MenuEntry::label(crate::short_text::clip(
                            title,
                            crate::short_text::Limit::Menu,
                        )),
                    );
                }
            }
            items.extend(port_chips::menu_items(&tab.ports));
            let owner = owner.clone();
            let id = id.to_owned();
            items.push(
                MenuItem::new("tab-rename", "Rename")
                    .disabled(tab.closing || tab.exited)
                    .on_select(move |window, cx| {
                        let _ =
                            owner.update(cx, |view, cx| view.begin_shell_rename(&id, window, cx));
                    })
                    .into(),
            );
        }
        let cwd = tab.cwd.clone();
        items.push(
            MenuItem::new("tab-copy-cwd", "Copy Working Directory")
                .disabled(cwd.is_empty())
                .on_select(move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(cwd.clone()))
                })
                .into(),
        );
        let cwd = tab.cwd.clone();
        items.push(
            MenuItem::new("tab-reveal", "Reveal in Finder")
                .disabled(cwd.is_empty())
                .on_select(move |_, cx| cx.reveal_path(std::path::Path::new(&cwd)))
                .into(),
        );
        if tab.kind == TabKind::Agent {
            let task = self.state.as_ref().and_then(|state| state.workspace(id));
            let wake = task.is_some_and(|task| task.status == "hibernated");
            let enabled = !tab.closing
                && task.is_some_and(|task| {
                    if wake {
                        task.can_wake()
                    } else {
                        task.can_hibernate()
                    }
                });
            let id = id.to_owned();
            items.push(
                MenuItem::new(
                    "tab-hibernate-wake",
                    if wake { "Wake" } else { "Hibernate" },
                )
                .disabled(!enabled)
                .on_select(move |window, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.task_command(
                            if wake {
                                daemon::Mutation::Wake { task: id.clone() }
                            } else {
                                daemon::Mutation::Hibernate { task: id.clone() }
                            },
                            window,
                            cx,
                        )
                    });
                })
                .into(),
            );
        }
        if let Some(session) = self.terminals.get(id) {
            items.push(MenuEntry::Separator);
            items.extend(session.menu_items());
        }
        items
    }

    /// Move Left and Move Right step a tab one place along its strip. Each is
    /// disabled at its end, and nothing passes the Overview.
    fn tab_order_items(&self, id: &str, owner: WeakEntity<Project>) -> Vec<MenuEntry> {
        if !self
            .panes
            .panes()
            .iter()
            .any(|pane| pane.tabs.iter().any(|tab| tab.id == id))
        {
            return Vec::new();
        }
        [
            ("tab-move-left", "Move Left", -1),
            ("tab-move-right", "Move Right", 1),
        ]
        .into_iter()
        .map(|(key, label, step)| {
            let owner = owner.clone();
            let id = id.to_owned();
            MenuItem::new(key, label)
                .disabled(self.strip_step(&id, step).is_none())
                .on_select(move |window, cx| {
                    let _ = owner.update(cx, |view, cx| view.move_tab_along(&id, step, window, cx));
                })
                .into()
        })
        .collect()
    }

    /// Where one step along its strip takes tab `id`: its pane and the gap there.
    fn strip_step(
        &self,
        id: &str,
        step: isize,
    ) -> Option<(crate::panes::Tab, crate::panes::PaneId, usize)> {
        let pane = self
            .panes
            .panes()
            .into_iter()
            .find(|pane| pane.tabs.iter().any(|tab| tab.id == id))?;
        let index = pane.tabs.iter().position(|tab| tab.id == id)?;
        let tab = pane.tabs[index].clone();
        let gap = if step < 0 {
            index.checked_sub(1)?
        } else {
            (index + 1 < pane.tabs.len()).then_some(index + 2)?
        };
        let gap = self.strip_gap(&tab, pane.id, gap)?;
        (gap != index && gap != index + 1).then_some((tab, pane.id, gap))
    }

    /// Moves tab `id` one place along its strip: left for a negative step, right otherwise.
    pub(super) fn move_tab_along(
        &mut self,
        id: &str,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((tab, pane, gap)) = self.strip_step(id, step) {
            self.move_to_pane(&tab, pane, crate::panes::Zone::Gap(gap), window, cx);
        }
    }

    fn begin_shell_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self
            .tabs
            .values()
            .find_map(|tabs| tabs.get(id))
            .filter(|tab| tab.kind == TabKind::Shell && !tab.closing && !tab.exited)
        else {
            return;
        };
        let title = tab.title.clone();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&input, window, |view, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.submit_shell_rename(window, cx);
            }
        })
        .detach();
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.rename_shell = Some(RenameShell {
            id: id.into(),
            input,
            pending: false,
            error: None,
        });
        cx.defer_in(window, |view, window, cx| {
            if let Some(rename) = &view.rename_shell {
                rename.input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
        cx.notify();
    }

    fn submit_shell_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = &mut self.rename_shell else {
            return;
        };
        if rename.pending {
            return;
        }
        let title = rename.input.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().any(char::is_control) {
            rename.error = Some("Enter a shell name without control characters".into());
            cx.notify();
            return;
        }
        rename.pending = true;
        rename.error = None;
        let id = rename.id.clone();
        let updates = daemon::mutate(
            self.endpoint.clone(),
            daemon::Mutation::RenameShell {
                id: id.clone(),
                title,
            },
        );
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    match result {
                        Ok(daemon::MutationResult::Shell(shell)) => {
                            for tabs in view.tabs.values_mut() {
                                tabs.rename_shell(&shell.id, &shell.title);
                            }
                            if view
                                .rename_shell
                                .as_ref()
                                .is_some_and(|rename| rename.id == id)
                            {
                                view.rename_shell = None;
                                view.focus_terminal(window, cx);
                            }
                        }
                        result => {
                            if let Some(rename) =
                                view.rename_shell.as_mut().filter(|rename| rename.id == id)
                            {
                                rename.pending = false;
                                rename.error = Some(match result {
                                    Err(error) => error,
                                    _ => "The daemon returned an unexpected rename response".into(),
                                });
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

    pub(super) fn rename_shell_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(rename) = &self.rename_shell else {
            return div().into_any_element();
        };
        Dialog::new("rename-shell-dialog")
            .open(true)
            .title("Rename shell")
            .track_focus(&rename.input.read(cx).focus_handle(cx))
            .w(px(360.))
            .child(
                div()
                    .id("rename-shell-fields")
                    .role(Role::Group)
                    .aria_label("Rename shell")
                    // Single-line inputs propagate Enter to the dialog's Confirm action.
                    .on_action(cx.listener(
                        |view, _: &gpui_kit::base::actions::Confirm, window, cx| {
                            view.submit_shell_rename(window, cx);
                            cx.stop_propagation();
                        },
                    ))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2))
                    .child(
                        Input::new(&rename.input)
                            .id("rename-shell-name")
                            .accessibility_label("Shell name")
                            .disabled(rename.pending),
                    ),
            )
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new("rename-shell-cancel")
                            .ghost()
                            .label("Cancel")
                            .disabled(rename.pending)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.rename_shell = None;
                                view.focus_terminal(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("rename-shell-submit")
                            .label("Rename")
                            .disabled(rename.pending)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.submit_shell_rename(window, cx)
                            })),
                    )
                    .children(
                        rename.error.clone().map(|error| {
                            crate::ui::kit::ErrorMark::new("rename-shell-error", error)
                        }),
                    ),
            )
            .on_open_change({
                let owner = cx.weak_entity();
                move |open, window, cx| {
                    if !open {
                        let _ = owner.update(cx, |view, cx| {
                            view.rename_shell = None;
                            view.focus_terminal(window, cx);
                            cx.notify();
                        });
                    }
                }
            })
            .into_any_element()
    }
}
