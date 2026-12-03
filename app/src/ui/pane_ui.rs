use super::*;
use crate::panes::{Axis, PaneId, Tab, Tree, Zone};
use gpui_kit::base::ElementExt as _;

/// The bounds of each tab in a strip, by its index in the pane, recorded at prepaint.
pub(super) type StripEdges = Rc<RefCell<std::collections::BTreeMap<usize, Bounds<Pixels>>>>;

#[derive(Clone)]
pub(super) struct TabDrag {
    project: EntityId,
    tab: Tab,
    title: String,
}

#[cfg(test)]
mod tests {
    use super::{Endpoint, Project, Tab, Zone, daemon};
    use gpui_kit::{
        AppContext, Bounds, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
        TestAppContext, Window, div, point, px, size,
    };

    struct Host(Entity<Project>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn report_uses_normal_tabs_and_settlement_protects_all_close_paths(cx: &mut TestAppContext) {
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
                            daemon::TaskInfo {
                                id: "live".into(),
                                ..Default::default()
                            },
                            daemon::TaskInfo {
                                id: "settled".into(),
                                settled: true,
                                ..Default::default()
                            },
                        ],
                    ));
                    view.open_workspace_report("live", window, cx);
                    assert_eq!(view.panes.active().unwrap().id, "report:live");
                    assert!(view.showing_workspace_report());
                    assert!(view.visible_ids().is_empty());
                    assert!(view.terminals.is_empty());
                    view.close_tab("report:live", window, cx);
                    assert!(view.tabs["live"].get("report:live").is_none());
                    view.select("settled", window, cx);
                    assert_eq!(view.panes.active().unwrap().id, "report:settled");
                    view.close_tab("report:settled", window, cx);
                    assert!(view.tabs["settled"].get("report:settled").is_some());
                    let menu = view.tab_context_items("report:settled", cx.weak_entity(), cx);
                    assert!(
                        !menu
                            .iter()
                            .any(|item| item.key().is_some_and(|key| key.as_ref() == "tab-close"))
                    );
                })
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn context_menu_order_and_disabled_states_follow_the_clicked_pane(cx: &mut TestAppContext) {
        use crate::{
            daemon::{ShellInfo, TaskInfo},
            workspace_tabs::WorkspaceTabs,
        };
        use gpui_cn::MenuEntry;
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.background_executor.allow_parking();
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
        window.update(cx, |host, _, cx| { host.0.update(cx, |view, cx| {
            let busy = TaskInfo { id: "busy".into(), agent: Some("codex".into()), status: "waiting".into(), has_terminal: true, workspace: Some("root".into()), ..Default::default() };
            let mut tabs = WorkspaceTabs::default(); tabs.sync_agents(&[&busy]);
            for i in 1..=3 { tabs.add_shell(&ShellInfo { id: format!("root.{i}"), task: "root".into(), title: format!("Shell {i}"), cwd: if i == 2 { "".into() } else { "/fixture".into() }, ..Default::default() }); }
            view.state = Some(super::super::test_support::state(vec![], vec![busy]));
            for id in ["busy", "root.1", "root.2", "root.3"] { view.panes.show(Tab { workspace: "root".into(), id: id.into() }); }
            view.tabs.insert("root".into(), tabs);
            view.pane_area = size(px(1001.), px(700.)); view.pane_minimum = size(px(180.), px(138.));
            let menu = |view: &Project, id: &str| view.tab_context_items(id, cx.weak_entity(), cx);
            let disabled = |entries: &[MenuEntry], key: &str| entries.iter().find_map(|entry| match entry { MenuEntry::Item(item) if item.key().as_ref() == key => Some(item.is_disabled()), _ => None }).unwrap();
            let middle = menu(view, "root.2");
            assert_eq!(middle.iter().map(|entry| match entry { MenuEntry::Item(item) => item.label().to_string(), MenuEntry::Separator => "|".into(), _ => panic!("unexpected menu row") }).collect::<Vec<_>>(),
                ["Close", "Close Others", "Close to the Right", "Close All in This Pane", "|", "Move Left", "Move Right", "Move to New Pane Right", "Move to New Pane Down", "|", "Rename", "Copy Working Directory", "Reveal in Finder"]);
            assert!(!disabled(&middle, "tab-close-right"));
            assert!(!disabled(&middle, "tab-close-others"));
            assert!(!disabled(&middle, "tab-rename"));
            assert!(disabled(&middle, "tab-copy-cwd")); assert!(disabled(&middle, "tab-reveal"));
            assert!(disabled(&menu(view, "root.3"), "tab-close-right"));
            view.tabs.get_mut("root").unwrap().get_mut("root.2").unwrap().closing = true;
            let closing = menu(view, "root.2");
            assert!(disabled(&closing, "tab-close")); assert!(disabled(&closing, "tab-rename"));
            view.panes = Default::default(); view.panes.show(Tab { workspace: "root".into(), id: "root.3".into() });
            let only = menu(view, "root.3");
            for key in ["tab-close-others", "tab-close-right", "tab-move-left", "tab-move-right", "move-tab-0", "move-tab-1"] { assert!(disabled(&only, key), "{key}"); }
            assert!(!disabled(&only, "tab-close-all"));
            view.panes = Default::default(); view.panes.show(Tab { workspace: "root".into(), id: "busy".into() });
            let active = menu(view, "busy");
            assert!(!disabled(&active, "tab-close")); assert!(!disabled(&active, "tab-close-all"));
            for entry in &active { if let MenuEntry::Item(item) = entry { assert!(item.description_text().is_none()); } }
            assert!(disabled(&active, "tab-hibernate-wake"));
            assert!(!active.iter().any(|entry| entry.key().is_some_and(|key| key.as_ref() == "tab-rename")));
            let task = &mut view.state.as_mut().unwrap().tasks[0]; task.status = "hibernated".into(); task.paused = true;
            let wake = menu(view, "busy");
            assert!(!disabled(&wake, "tab-close-all")); assert!(!disabled(&wake, "tab-hibernate-wake"));
            assert!(wake.iter().any(|entry| matches!(entry, MenuEntry::Item(item) if item.label().as_ref() == "Wake")));
        }); }).unwrap();
    }

    #[gpui_kit::test]
    fn sidebar_task_selection_focuses_its_existing_pane_before_polling(cx: &mut TestAppContext) {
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
                    let mut state = super::super::test_support::state(
                        vec![],
                        vec![daemon::TaskInfo {
                            id: "helper".into(),
                            workspace: Some("root".into()),
                            has_terminal: true,
                            status: "working".into(),
                            agent: Some("claude".into()),
                            ..Default::default()
                        }],
                    );
                    state.root.has_terminal = true;
                    state.root.agent = Some("codex".into());
                    state.root.status = "working".into();
                    state.root.shells.push(daemon::ShellInfo {
                        id: "root.1".into(),
                        task: "root".into(),
                        ..Default::default()
                    });
                    let mut tabs = super::super::WorkspaceTabs::default();
                    tabs.sync_agents(&crate::workspaces::agents(&state, "root"));
                    view.tabs.insert("root".into(), tabs);
                    view.state = Some(state);
                    view.managed = true;
                    view.presented = false;
                    for id in ["root", "helper", "root.1"] {
                        view.panes.show(Tab {
                            workspace: "root".into(),
                            id: id.into(),
                        });
                    }
                    view.panes.move_tab(
                        &Tab {
                            workspace: "root".into(),
                            id: "root".into(),
                        },
                        1,
                        Zone::Right,
                    );
                    let owner_pane = view.panes.focused;
                    view.panes.focus(1);
                    view.sync_pane_context();
                    view.select("root", window, cx);
                    assert_eq!(view.panes.focused, owner_pane);
                    assert_eq!(view.panes.active().unwrap().id, "root");
                    view.select("helper", window, cx);
                    assert_eq!(view.panes.focused, 1);
                    assert_eq!(view.panes.active().unwrap().id, "helper");
                });
            })
            .unwrap();
    }

    fn agent(id: &str, workspace: Option<&str>) -> daemon::TaskInfo {
        daemon::TaskInfo {
            id: id.into(),
            workspace: workspace.map(Into::into),
            review_of: workspace.map(Into::into),
            has_terminal: true,
            status: "working".into(),
            agent: Some(
                if workspace.is_some() {
                    "claude"
                } else {
                    "codex"
                }
                .into(),
            ),
            ..Default::default()
        }
    }

    fn pane_ids(view: &Project, pane: super::PaneId) -> Vec<String> {
        view.panes
            .pane(pane)
            .unwrap()
            .tabs
            .iter()
            .map(|tab| tab.id.clone())
            .collect()
    }

    #[gpui_kit::test]
    fn sidebar_selection_shows_only_that_workspace_in_the_focused_pane(cx: &mut TestAppContext) {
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
                    let mut tasks = Vec::new();
                    for (owner, reviewer) in [("t107", "t115"), ("t112", "t114"), ("t113", "t116")]
                    {
                        tasks.push(agent(owner, None));
                        tasks.push(agent(reviewer, Some(owner)));
                    }
                    view.state = Some(super::super::test_support::state(vec![], tasks));
                    view.managed = true;
                    view.presented = false;
                    let pane = view.panes.focused;
                    for id in ["t107", "t112", "t113"] {
                        view.select(id, window, cx);
                    }
                    // Before the fix: t107 t115 t112 t114 t113 t116.
                    assert_eq!(pane_ids(view, pane), ["t113", "t116"]);
                    // A settled workspace (whose exited terminals the daemon keeps) leaves
                    // every pane, even one the user split off.
                    view.select("t107", window, cx);
                    view.panes.move_tab(
                        &Tab {
                            workspace: "t107".into(),
                            id: "t115".into(),
                        },
                        pane,
                        Zone::Right,
                    );
                    let split = view.panes.focused;
                    view.panes.focus(pane);
                    view.select("t112", window, cx);
                    let state = view.state.as_mut().unwrap();
                    for task in &mut state.tasks {
                        if task.id == "t107" || task.workspace.as_deref() == Some("t107") {
                            task.settled = true;
                        }
                    }
                    view.refresh(window, cx);
                    assert!(view.panes.pane(split).is_none());
                    assert_eq!(pane_ids(view, view.panes.focused), ["t112", "t114"]);
                });
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn restored_tabs_settlement_and_dragged_tabs_follow_workspace_selection(
        cx: &mut TestAppContext,
    ) {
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
                        vec![agent("a", None), agent("b", None), agent("c", None)],
                    ));
                    view.managed = true;
                    view.presented = false;
                    view.select("a", window, cx);
                    let first = view.panes.focused;
                    // Recreate a persisted layout with tabs accumulated by the old app.
                    for id in ["b", "c"] {
                        view.panes.show(Tab {
                            workspace: id.into(),
                            id: id.into(),
                        });
                    }
                    view.panes =
                        serde_json::from_value(serde_json::to_value(&view.panes).unwrap()).unwrap();
                    view.state
                        .as_mut()
                        .unwrap()
                        .workspace_mut("b")
                        .unwrap()
                        .settled = true;
                    view.sync_panes(cx);
                    assert_eq!(pane_ids(view, first), ["a", "c"]);
                    view.select("c", window, cx);
                    assert_eq!(pane_ids(view, first), ["c"]);

                    // Settled workspaces remain inspectable until another is selected.
                    view.select("b", window, cx);
                    assert_eq!(pane_ids(view, first), ["b", "report:b"]);
                    assert_eq!(view.panes.active().unwrap().id, "report:b");
                    view.sync_panes(cx);
                    assert_eq!(pane_ids(view, first), ["b", "report:b"]);
                    view.select("c", window, cx);
                    assert!(
                        view.panes
                            .containing(&Tab {
                                workspace: "b".into(),
                                id: "b".into()
                            })
                            .is_none()
                    );

                    // Mixing by drag survives polling; selecting a workspace replaces
                    // that pane's tabs, including tabs dragged into it.
                    let a = Tab {
                        workspace: "a".into(),
                        id: "a".into(),
                    };
                    let c = Tab {
                        workspace: "c".into(),
                        id: "c".into(),
                    };
                    view.panes.show(a.clone());
                    assert!(view.panes.move_tab(&a, first, Zone::Right));
                    let right = view.panes.focused;
                    assert!(view.panes.move_tab(&c, right, Zone::Center));
                    view.sync_pane_context();
                    view.sync_panes(cx);
                    assert_eq!(pane_ids(view, right), ["a", "c"]);
                    view.select("c", window, cx);
                    assert_eq!(pane_ids(view, right), ["c"]);

                    // Selecting an empty workspace also clears the destination bar.
                    view.state.as_mut().unwrap().tasks.push(daemon::TaskInfo {
                        id: "empty".into(),
                        status: "draft".into(),
                        ..Default::default()
                    });
                    view.select("empty", window, cx);
                    assert!(pane_ids(view, right).is_empty());
                    assert_eq!(view.panes.context(), Some("empty"));
                });
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn a_reordered_strip_holds_through_reselection_new_tabs_and_a_restart(cx: &mut TestAppContext) {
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
                    let shell = |n: usize| daemon::ShellInfo {
                        id: format!("a.{n}"),
                        task: "a".into(),
                        title: format!("Shell {n}"),
                        ..Default::default()
                    };
                    let mut a = agent("a", None);
                    a.shells = vec![shell(1), shell(2)];
                    view.state = Some(super::super::test_support::state(
                        vec![],
                        vec![a, agent("b", None)],
                    ));
                    view.managed = true;
                    view.presented = false;
                    view.select("a", window, cx);
                    let pane = view.panes.focused;
                    assert_eq!(pane_ids(view, pane), ["a", "a.1", "a.2"]);
                    let tab = |id: &str| Tab {
                        workspace: "a".into(),
                        id: id.into(),
                    };
                    view.move_to_pane(&tab("a.2"), pane, Zone::Gap(0), window, cx);
                    assert_eq!(pane_ids(view, pane), ["a.2", "a", "a.1"]);
                    assert_eq!(view.tabs["a"].order(), ["a.2", "a", "a.1"]);
                    view.select("b", window, cx);
                    assert_eq!(pane_ids(view, pane), ["b"]);
                    view.select("a", window, cx);
                    assert_eq!(pane_ids(view, pane), ["a.2", "a", "a.1"]);
                    view.state
                        .as_mut()
                        .unwrap()
                        .workspace_mut("a")
                        .unwrap()
                        .shells
                        .push(shell(3));
                    view.refresh(window, cx);
                    assert_eq!(pane_ids(view, pane), ["a.2", "a", "a.1", "a.3"]);
                    // A restart rebuilds the tabs from the daemon and the saved layout.
                    view.panes =
                        serde_json::from_value(serde_json::to_value(&view.panes).unwrap()).unwrap();
                    view.tabs.clear();
                    view.refresh(window, cx);
                    assert_eq!(view.tabs["a"].order(), ["a.2", "a", "a.1", "a.3"]);
                    assert_eq!(pane_ids(view, pane), ["a.2", "a", "a.1", "a.3"]);
                    // A never-reordered workspace keeps the default order.
                    assert!(!view.tabs["b"].reordered());
                });
            })
            .unwrap();
    }

    struct Center(Entity<Project>);

    impl Render for Center {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                div()
                    .size_full()
                    .child(view.center(size(px(800.), px(528.)), cx))
            })
        }
    }

    #[gpui_kit::test]
    fn dragging_a_tab_over_a_strip_drops_it_at_the_nearest_gap(cx: &mut TestAppContext) {
        use gpui_kit::{Pixels, test::TestWindowExt as _};
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let view = cx.new(|cx| Project::new(endpoint.clone(), None, None, window, cx));
            view.update(cx, |view, cx| {
                let mut a = agent("a", None);
                a.shells = (1..=2)
                    .map(|n| daemon::ShellInfo {
                        id: format!("a.{n}"),
                        task: "a".into(),
                        title: format!("Shell {n}"),
                        ..Default::default()
                    })
                    .collect();
                view.state = Some(super::super::test_support::state(vec![], vec![a]));
                view.managed = true;
                view.presented = false;
                view.pane_area = size(px(800.), px(528.));
                view.pane_minimum = size(px(180.), px(138.));
                view.select("a", window, cx);
            });
            project = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Center(view)
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        let view = project.unwrap();
        let ids = |cx: &mut TestAppContext, pane| cx.read(|cx| pane_ids(view.read(cx), pane));
        let left_of = |bounds: Bounds<Pixels>| point(bounds.left() + px(6.), bounds.center().y);
        cx.update_window(window.into(), |_, window, cx| {
            let from = window.find("a.2").bounds().center();
            window.drag(from, left_of(window.find("a").bounds()), cx);
        })
        .unwrap();
        assert_eq!(ids(cx, 1), ["a.2", "a", "a.1"]);
        cx.read(|cx| assert!(view.read(cx).drop_zone.is_none()));

        view.update(cx, |view, _| {
            let tab = |id: &str| Tab {
                workspace: "a".into(),
                id: id.into(),
            };
            assert!(view.panes.move_tab(&tab("a.1"), 1, Zone::Right));
        });
        let right = cx.read(|cx| view.read(cx).panes.focused);
        cx.update_window(window.into(), |_, window, cx| {
            // The split above needs a frame before its tabs can be found.
            window.render_frame(cx);
            let from = window.find("a.2").bounds().center();
            window.drag(from, left_of(window.find("a.1").bounds()), cx);
        })
        .unwrap();
        assert_eq!(ids(cx, right), ["a.2", "a.1"]);
        assert_eq!(ids(cx, 1), ["a"]);
        cx.read(|cx| assert_eq!(view.read(cx).tabs["a"].order(), ["a", "a.2", "a.1"]));

        // Over the terminal area, the split edges behave as before.
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let from = window.find("a").bounds().center();
            // The right pane spans the right half of the 800 x 560 center.
            window.drag(from, point(px(792.), px(300.)), cx);
        })
        .unwrap();
        cx.read(|cx| {
            let view = view.read(cx);
            assert_eq!(view.panes.panes().len(), 2);
            assert_eq!(pane_ids(view, view.panes.focused), ["a"]);
            assert_eq!(pane_ids(view, right), ["a.2", "a.1"]);
        });
    }

    #[gpui_kit::test]
    fn focused_pane_updates_workspace_selection_and_changes_subscription(cx: &mut TestAppContext) {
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
                    let (selection, changes) = std::sync::mpsc::channel();
                    view.diff_selection = Some(selection);
                    let a = Tab {
                        workspace: "a".into(),
                        id: "a.1".into(),
                    };
                    let b = Tab {
                        workspace: "b".into(),
                        id: "b.1".into(),
                    };
                    for tab in [&a, &b] {
                        view.tabs
                            .entry(tab.workspace.clone())
                            .or_default()
                            .add_shell(&daemon::ShellInfo {
                                id: tab.id.clone(),
                                task: tab.workspace.clone(),
                                ..Default::default()
                            });
                        view.panes.show(tab.clone());
                    }
                    view.panes.move_tab(&b, 1, Zone::Right);
                    let right = view.panes.focused;
                    view.focus_pane(1, window, cx);
                    assert_eq!(view.selected, "a");
                    assert_eq!(view.tabs["a"].selected.as_deref(), Some("a.1"));
                    assert_eq!(changes.try_recv().unwrap(), "a");
                    view.focus_pane(right, window, cx);
                    assert_eq!(view.selected, "b");
                    assert_eq!(view.tabs["b"].selected.as_deref(), Some("b.1"));
                    assert_eq!(changes.try_recv().unwrap(), "b");
                    view.panes.show_empty("empty".into());
                    view.sync_pane_context();
                    assert_eq!(view.selected, "empty");
                    assert_eq!(changes.try_recv().unwrap(), "empty");
                    view.pane_area = size(px(1001.), px(700.));
                    view.pane_minimum = size(px(180.), px(138.));
                    let (cell, padding) =
                        crate::terminal_preferences::appearance(&view.terminal_settings)
                            .measure(window, cx);
                    let expected = gpui_cn::terminal::Geometry::new(
                        Bounds::new(point(px(0.), px(0.)), size(px(492.), px(668.))),
                        cell,
                        padding,
                        true,
                    );
                    assert_eq!(
                        view.focused_terminal_size(window, cx),
                        Some((expected.columns, expected.rows))
                    );
                });
            })
            .unwrap();
    }
}
impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(TAB_HEIGHT))
            .px(px(SPACE_2))
            .flex()
            .items_center()
            .bg(rgb(TAB_BAR))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .child(self.title.clone())
    }
}

#[derive(Clone)]
struct DividerDrag {
    project: EntityId,
    split: u64,
    horizontal: bool,
    grab: Rc<Cell<Pixels>>,
}

fn pane_menu(cx: &mut Context<Project>) -> Entity<MenuState> {
    let menu = cx.new(MenuState::new);
    cx.observe(&menu, |_, _, cx| cx.notify()).detach();
    menu
}
impl Render for DividerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Project {
    pub(super) fn focused_terminal_size(
        &self,
        window: &mut Window,
        cx: &App,
    ) -> Option<(u16, u16)> {
        if self.grid.is_none()
            && let Some((_, rect)) = self
                .panes
                .tree
                .rectangles(self.pane_rect(), self.minimum())
                .into_iter()
                .find(|(id, _)| *id == self.panes.focused)
            && rect.width > 0.
            && rect.height > TAB_HEIGHT
        {
            let (cell, padding) = crate::terminal_preferences::appearance(&self.terminal_settings)
                .measure(window, cx);
            let bounds = Bounds::new(
                point(px(0.), px(0.)),
                size(
                    px(rect.width - (TERMINAL_PADDING_X - TERMINAL_PADDING_Y) * 2.),
                    px(rect.height - TAB_HEIGHT),
                ),
            );
            let geometry = gpui_cn::terminal::Geometry::new(bounds, cell, padding, true);
            return Some((geometry.columns, geometry.rows));
        }
        self.panes
            .active()
            .and_then(|tab| self.terminals.get(&tab.id))
            .and_then(Session::viewport)
            .map(|viewport| (viewport.columns(), viewport.rows()))
    }

    pub(super) fn minimum_pane_size(&self, window: &mut Window, cx: &App) -> Size<Pixels> {
        let (cell, padding) =
            crate::terminal_preferences::appearance(&self.terminal_settings).measure(window, cx);
        size(
            cell.width * 20. + padding * 2. + px((TERMINAL_PADDING_X - TERMINAL_PADDING_Y) * 2.),
            cell.height * 6. + padding * 2. + px(TAB_HEIGHT + ROW),
        )
    }

    fn pane_rect(&self) -> crate::panes::Rect {
        crate::panes::Rect {
            width: self.pane_area.width.into(),
            height: self.pane_area.height.into(),
            ..Default::default()
        }
    }
    fn minimum(&self) -> (f32, f32) {
        (
            self.pane_minimum.width.into(),
            self.pane_minimum.height.into(),
        )
    }
    fn can_split(&self, target: PaneId, zone: Zone) -> bool {
        let Some((axis, _)) = zone.split() else {
            return true;
        };
        self.panes
            .tree
            .rectangles(self.pane_rect(), self.minimum())
            .iter()
            .find(|(id, _)| *id == target)
            .is_some_and(|(_, rect)| {
                if axis == Axis::Horizontal {
                    rect.width >= f32::from(self.pane_minimum.width) * 2. + 1.
                } else {
                    rect.height >= f32::from(self.pane_minimum.height) * 2. + 1.
                }
            })
    }

    pub(super) fn navigate_pane(
        &mut self,
        direction: Zone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panes
            .focus_direction(direction, self.pane_rect(), self.minimum());
        self.focus_pane(self.panes.focused, window, cx);
    }
    pub(super) fn cycle_pane_tab(
        &mut self,
        direction: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.panes.pane(self.panes.focused)
            && !pane.tabs.is_empty()
        {
            let index = pane
                .tabs
                .iter()
                .position(|tab| pane.active.as_ref() == Some(tab))
                .unwrap_or(0);
            let next = (index as isize + direction).rem_euclid(pane.tabs.len() as isize) as usize;
            let tab = pane.tabs[next].id.clone();
            self.select_tab(&tab, window, cx);
        }
    }
    pub(super) fn split_focused(
        &mut self,
        zone: Zone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.grid.is_some() {
            return;
        }
        if !self.can_split(self.panes.focused, zone) {
            return;
        }
        let Some(active) = self.panes.active().cloned() else {
            return;
        };
        if let Some(next) = self.panes.next_tab(&self.ordered_pane_tabs()) {
            self.move_to_pane(&next, self.panes.focused, zone, window, cx);
        } else {
            self.new_shell_placed(active.workspace, self.panes.focused, Some(zone), window, cx);
        }
    }

    fn ordered_pane_tabs(&self) -> Vec<Tab> {
        self.state
            .as_ref()
            .map(|state| {
                state
                    .workspaces()
                    .filter(|task| {
                        task.workspace.is_none() && (!task.settled || task.id == self.selected)
                    })
                    .flat_map(|task| {
                        self.tabs.get(&task.id).into_iter().flat_map(move |tabs| {
                            tabs.tabs.iter().map(move |tab| Tab {
                                workspace: task.id.clone(),
                                id: tab.id.clone(),
                            })
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn show_workspace_tabs(&mut self, workspace: &str, selected: &str) {
        let tab = Tab {
            workspace: workspace.into(),
            id: selected.into(),
        };
        self.panes.show(tab);
        self.panes.keep_workspace(workspace);
        let focused = self.panes.focused;
        for tab in self
            .ordered_pane_tabs()
            .into_iter()
            .filter(|tab| tab.workspace == workspace)
        {
            if self.panes.containing(&tab).is_none() {
                self.panes.show(tab);
            }
        }
        self.panes.focus(focused);
        self.panes.show(Tab {
            workspace: workspace.into(),
            id: selected.into(),
        });
        self.panes.reconcile(&self.ordered_pane_tabs());
    }

    pub(super) fn sync_panes(&mut self, cx: &mut Context<Self>) {
        if self.grid.is_some() {
            return;
        }
        self.keep_tab_orders();
        let previous = self.panes.active().cloned();
        let ordered = self.ordered_pane_tabs();
        let tabs = &self.tabs;
        self.diff_tabs
            .retain(|id, _| tabs.values().any(|tabs| tabs.get(id).is_some()));
        self.panes
            .retain_workspaces(|id| self.tabs.contains_key(id));
        self.panes.reconcile(&ordered);
        if self
            .bulk_close
            .as_ref()
            .is_some_and(|warning| !ordered.iter().any(|tab| tab.id == warning.anchor))
        {
            self.bulk_close = None;
        }
        if self.panes.active().is_none()
            && let Some(id) = self
                .tabs
                .get(&self.selected)
                .and_then(WorkspaceTabs::active)
                .map(|tab| tab.id.clone())
        {
            self.show_workspace_tabs(&self.selected.clone(), &id);
        }
        // New daemon tabs join the pane already showing that workspace.
        let focused = self.panes.focused;
        for tab in &ordered {
            if self.panes.containing(tab).is_none()
                && let Some(id) = self
                    .panes
                    .panes()
                    .into_iter()
                    .find(|pane| pane.tabs.iter().any(|item| item.workspace == tab.workspace))
                    .map(|pane| pane.id)
            {
                let active = self.panes.pane(id).and_then(|pane| pane.active.clone());
                self.panes.focus(id);
                self.panes.show(tab.clone());
                if let Some(active) = active {
                    self.panes.show(active);
                }
            }
            self.tab_context_menus
                .entry(tab.id.clone())
                .or_insert_with(|| pane_menu(cx));
            if self
                .tabs
                .get(&tab.workspace)
                .and_then(|tabs| tabs.get(&tab.id))
                .is_some_and(|tab| tab.kind == TabKind::Shell)
            {
                self.sidebar_shell_menus
                    .entry(tab.id.clone())
                    .or_insert_with(|| pane_menu(cx));
            }
        }
        self.panes.focus(focused);
        self.panes.reconcile(&ordered);
        for pane in self.panes.panes() {
            self.pane_menus
                .entry(pane.id)
                .or_insert_with(|| (pane_menu(cx), pane_menu(cx), pane_menu(cx)));
            self.tab_scroll
                .entry(format!("pane-{}", pane.id))
                .or_default();
        }
        if previous
            .as_ref()
            .is_none_or(|tab| tab.workspace == self.selected || !ordered.contains(tab))
        {
            self.sync_pane_context();
        }
    }

    /// A reordered workspace's order lives in the layout, so it outlives the
    /// app; a workspace rebuilt after a restart takes it back.
    fn keep_tab_orders(&mut self) {
        for (workspace, tabs) in &mut self.tabs {
            if tabs.reordered() {
                self.panes.remember_order(workspace, tabs.order());
            } else if let Some(order) = self.panes.tab_order(workspace) {
                tabs.restore_order(order);
            }
        }
        if let Some(state) = &self.state {
            self.panes
                .retain_orders(|workspace| state.workspace(workspace).is_some());
        }
    }

    fn is_overview(&self, tab: &Tab) -> bool {
        self.tabs
            .get(&tab.workspace)
            .and_then(|tabs| tabs.get(&tab.id))
            .is_some_and(|tab| tab.kind == TabKind::Overview)
    }

    /// The strip gap `tab` may take in `pane`: the Overview doesn't move along a
    /// strip, and nothing goes before it.
    pub(super) fn strip_gap(&self, tab: &Tab, pane: PaneId, gap: usize) -> Option<usize> {
        if self.is_overview(tab) {
            return None;
        }
        let first = self.panes.pane(pane)?.tabs.first();
        Some(gap.max(usize::from(
            first.is_some_and(|first| self.is_overview(first)),
        )))
    }

    /// Mirrors a strip move into the workspace's own order, which selection and
    /// restarts rebuild strips from.
    fn follow_strip(&mut self, tab: &Tab) {
        let Some(strip) = self
            .panes
            .containing(tab)
            .and_then(|id| self.panes.pane(id))
            .map(|pane| pane.tabs.clone())
        else {
            return;
        };
        let Some(tabs) = self.tabs.get_mut(&tab.workspace) else {
            return;
        };
        let at = strip.iter().position(|item| item == tab).unwrap();
        let index = |item: &Tab| tabs.tabs.iter().position(|own| own.id == item.id);
        let Some(from) = index(tab) else {
            return;
        };
        let sibling = |item: &&Tab| item.workspace == tab.workspace;
        let before = strip[..at].iter().rev().find(sibling).and_then(index);
        let after = strip[at + 1..].iter().find(sibling).and_then(index);
        let to = match (before, after) {
            (Some(before), _) => before + usize::from(before < from),
            (None, Some(after)) => after - usize::from(after > from),
            (None, None) => from,
        };
        tabs.move_tab(&tab.id, to);
        self.panes.remember_order(&tab.workspace, tabs.order());
    }

    pub(super) fn sync_pane_context(&mut self) {
        if let Some(workspace) = self.panes.context().map(str::to_owned)
            && workspace != self.selected
        {
            self.set_selection(workspace);
        }
        if let Some(tab) = self.panes.active().cloned() {
            if let Some(tabs) = self.tabs.get_mut(&tab.workspace) {
                tabs.select(&tab.id);
            }
        }
    }

    pub(super) fn focus_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_shell.is_some() {
            return;
        }
        let previous = (self.panes.focused, self.selected.clone());
        self.panes.focus(id);
        self.sync_pane_context();
        self.focus_terminal(window, cx);
        if previous != (self.panes.focused, self.selected.clone()) {
            cx.emit(ProjectEvent::Selected);
        }
        cx.notify();
    }

    pub(super) fn move_to_pane(
        &mut self,
        tab: &Tab,
        id: PaneId,
        zone: Zone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone = match zone {
            Zone::Gap(gap) => match self.strip_gap(tab, id, gap) {
                Some(gap) => Zone::Gap(gap),
                None => return,
            },
            zone => zone,
        };
        if self.can_split(id, zone) && self.panes.move_tab(tab, id, zone) {
            if let Zone::Gap(_) = zone {
                self.follow_strip(tab);
            }
            self.drop_zone = None;
            self.sync_pane_context();
            self.refresh(window, cx);
            self.focus_terminal(window, cx);
            cx.emit(ProjectEvent::Selected);
            cx.notify();
        }
    }

    /// The strip gap a dragged tab would take in `pane`, while the drag lasts.
    fn shown_gap(&self, pane: PaneId, cx: &App) -> Option<usize> {
        match self.drop_zone {
            Some((id, Zone::Gap(gap))) if id == pane && cx.has_active_drag() => Some(gap),
            _ => None,
        }
    }

    /// Wraps the strip tab at `index` in `pane` so the strip learns its edges
    /// and a dragged tab shows the insertion marker beside it.
    pub(super) fn strip_tab(
        &self,
        pane: PaneId,
        index: usize,
        leading: bool,
        tab: AnyElement,
        edges: &StripEdges,
        owner: &WeakEntity<Project>,
        cx: &App,
    ) -> AnyElement {
        let gap = self.shown_gap(pane, cx);
        let marker = || {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(2.))
                .bg(rgb(ACCENT))
        };
        let edges = edges.clone();
        let menu = self
            .panes
            .pane(pane)
            .and_then(|pane| pane.tabs.get(index))
            .and_then(|tab| self.fixture_tab_menu(&tab.id, owner));
        div()
            .relative()
            .h_full()
            .min_h_0()
            .flex_none()
            .flex()
            .items_stretch()
            .child(tab)
            .when(leading && gap == Some(index), |slot| {
                slot.child(marker().left_0())
            })
            .when(gap == Some(index + 1), |slot| {
                slot.child(marker().right_0())
            })
            .on_prepaint(move |bounds, window, cx| {
                edges.borrow_mut().insert(index, bounds);
                if let Some(menu) = menu {
                    menu(bounds, window, cx);
                }
            })
            .into_any_element()
    }

    /// Fixture runs open a tab's context menu without a pointer:
    /// `TREADLE_FIXTURE_TAB_MENU` names a file holding one tab id, and that
    /// tab's menu opens each time the file names it anew.
    fn fixture_tab_menu(
        &self,
        id: &str,
        owner: &WeakEntity<Project>,
    ) -> Option<impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static> {
        static FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        thread_local! {
            static OPENED: RefCell<String> = const { RefCell::new(String::new()) };
        }
        let file = FILE
            .get_or_init(|| {
                std::env::var_os("TREADLE_FIXTURE_RUN")?;
                std::env::var_os("TREADLE_FIXTURE_TAB_MENU").map(Into::into)
            })
            .as_ref()?;
        let target = std::fs::read_to_string(file).unwrap_or_default();
        if target.trim() != id || OPENED.with(|opened| *opened.borrow() == target) {
            return None;
        }
        OPENED.with(|opened| *opened.borrow_mut() = target);
        let menu = self.tab_context_menus.get(id)?.clone();
        let focus = self.tab_focus.clone();
        let (owner, id) = (owner.clone(), id.to_owned());
        Some(
            move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                window.defer(cx, move |window, cx| {
                    let Some(view) = owner.upgrade() else {
                        return;
                    };
                    let entries = view.read(cx).tab_context_items(&id, owner.clone(), cx);
                    menu.update(cx, |menu, cx| {
                        let anchor = gpui_cn::MenuAnchor::Point(bounds.bottom_left());
                        menu.open_for(entries, anchor, &focus, window, cx)
                    });
                });
            },
        )
    }

    /// Tracks a tab dragged over `pane`'s strip at the gap nearest the pointer.
    /// The Overview doesn't move along a strip, so it targets the pane instead.
    pub(super) fn track_strip_drag<E: InteractiveElement>(
        &self,
        strip: E,
        pane: PaneId,
        edges: StripEdges,
        cx: &mut Context<Self>,
    ) -> E {
        strip.on_drag_move(
            cx.listener(move |view, event: &DragMoveEvent<TabDrag>, _, cx| {
                let drag = event.drag(cx).clone();
                if drag.project != cx.entity_id() || !event.bounds.contains(&event.event.position) {
                    return;
                }
                let x = f32::from(event.event.position.x);
                let distance = |edge: &(usize, Pixels)| (f32::from(edge.1) - x).abs();
                let gap = edges
                    .borrow()
                    .iter()
                    .flat_map(|(index, bounds)| {
                        [(*index, bounds.left()), (index + 1, bounds.right())]
                    })
                    .min_by(|a, b| distance(a).total_cmp(&distance(b)))
                    .map(|(gap, _)| gap)
                    .unwrap_or_else(|| view.panes.pane(pane).map_or(0, |pane| pane.tabs.len()));
                let zone = view
                    .strip_gap(&drag.tab, pane, gap)
                    .map_or(Zone::Center, Zone::Gap);
                if view.drop_zone != Some((pane, zone)) {
                    view.drop_zone = Some((pane, zone));
                    cx.notify();
                }
            }),
        )
    }

    pub(super) fn drag_tab(
        &self,
        tab: &crate::workspace_tabs::Tab,
        label: gpui_kit::base::Tab,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Tab {
        let Some(workspace) = self
            .tabs
            .iter()
            .find_map(|(owner, tabs)| tabs.get(&tab.id).map(|_| owner.clone()))
        else {
            return label;
        };
        let drag = TabDrag {
            project: cx.entity_id(),
            tab: Tab {
                workspace,
                id: tab.id.clone(),
            },
            title: tab.title.clone(),
        };
        label.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
    }

    pub(super) fn tab_move_items(&self, id: &str, owner: WeakEntity<Project>) -> Vec<MenuEntry> {
        let Some(tab) = self
            .panes
            .panes()
            .into_iter()
            .flat_map(|pane| &pane.tabs)
            .find(|tab| tab.id == id)
            .cloned()
        else {
            return Vec::new();
        };
        let source = self.panes.containing(&tab).unwrap();
        let mut targets = vec![
            ("Move to New Pane Right".to_string(), source, Zone::Right),
            ("Move to New Pane Down".into(), source, Zone::Bottom),
        ];
        targets.extend(
            self.panes
                .panes()
                .iter()
                .enumerate()
                .filter(|(_, pane)| pane.id != source)
                .map(|(index, pane)| {
                    (format!("Move to Pane {}", index + 1), pane.id, Zone::Center)
                }),
        );
        targets
            .into_iter()
            .enumerate()
            .map(|(index, (label, target, zone))| {
                let owner = owner.clone();
                let tab = tab.clone();
                gpui_cn::MenuItem::new(format!("move-tab-{index}"), label)
                    .disabled(
                        zone != Zone::Center
                            && (!self.can_split(target, zone)
                                || self
                                    .panes
                                    .pane(source)
                                    .is_none_or(|pane| pane.tabs.len() < 2)),
                    )
                    .on_select(move |window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            view.move_to_pane(&tab, target, zone, window, cx)
                        });
                    })
                    .into()
            })
            .collect()
    }

    pub(super) fn center(&self, pane_size: Size<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let area = size(pane_size.width, pane_size.height + px(TAB_HEIGHT));
        div()
            .relative()
            .w(area.width)
            .h(area.height)
            .flex_none()
            .overflow_hidden()
            .child(self.pane_tree(&self.panes.tree, point(px(0.), px(0.)), area, cx))
            .into_any_element()
    }

    fn pane_tree(
        &self,
        tree: &Tree,
        origin: Point<Pixels>,
        area: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tree {
            Tree::Split {
                id,
                axis,
                first,
                second,
                ..
            } => {
                let horizontal = *axis == Axis::Horizontal;
                let extent = if horizontal { area.width } else { area.height };
                let first_extent = px(tree.extent(extent.into(), self.minimum()));
                let first_size = if horizontal {
                    size(first_extent, area.height)
                } else {
                    size(area.width, first_extent)
                };
                let second_origin = if horizontal {
                    point(origin.x + first_extent + px(1.), origin.y)
                } else {
                    point(origin.x, origin.y + first_extent + px(1.))
                };
                let second_size = if horizontal {
                    size((extent - first_extent - px(1.)).max(px(1.)), area.height)
                } else {
                    size(area.width, (extent - first_extent - px(1.)).max(px(1.)))
                };
                div()
                    .children([
                        self.pane_tree(first, origin, first_size, cx),
                        self.pane_tree(second, second_origin, second_size, cx),
                    ])
                    .child(self.pane_divider(
                        *id,
                        horizontal,
                        origin,
                        area,
                        first_extent,
                        first.minimum(self.minimum()),
                        second.minimum(self.minimum()),
                        cx,
                    ))
                    .into_any_element()
            }
            Tree::Leaf(pane) => {
                let id = pane.id;
                let index = self
                    .panes
                    .panes()
                    .iter()
                    .position(|item| item.id == id)
                    .unwrap_or(0)
                    + 1;
                let workspace = pane
                    .active
                    .as_ref()
                    .map(|tab| tab.workspace.as_str())
                    .or(pane.empty_workspace.as_deref())
                    .unwrap_or(&self.selected);
                let name = self
                    .state
                    .as_ref()
                    .and_then(|state| state.workspace(workspace))
                    .map(workspace_name)
                    .unwrap_or_else(|| workspace.into());
                div()
                    .id(SharedString::from(format!("pane-{id}")))
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(area.width)
                    .h(area.height)
                    .role(Role::Group)
                    .aria_label(format!("Pane {index}, {name}"))
                    .capture_any_mouse_down(
                        cx.listener(move |view, _, window, cx| view.focus_pane(id, window, cx)),
                    )
                    .on_drag_move(cx.listener(
                        move |view, event: &DragMoveEvent<TabDrag>, _, cx| {
                            if event.drag(cx).project != cx.entity_id() {
                                return;
                            }
                            let next = if event.bounds.contains(&event.event.position) {
                                let p = event.event.position - event.bounds.origin;
                                // Over the tab strip, the strip places the gap.
                                if f32::from(p.y) < TAB_HEIGHT {
                                    return;
                                }
                                Some((
                                    id,
                                    Zone::at(
                                        p.x.into(),
                                        p.y.into(),
                                        event.bounds.size.width.into(),
                                        event.bounds.size.height.into(),
                                        TAB_HEIGHT,
                                    ),
                                ))
                            } else if view.drop_zone.is_some_and(|(pane, _)| pane == id) {
                                None
                            } else {
                                return;
                            };
                            if next != view.drop_zone {
                                view.drop_zone = next;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(cx.listener(move |view, drag: &TabDrag, window, cx| {
                        if drag.project == cx.entity_id() {
                            let zone = view
                                .drop_zone
                                .filter(|(pane, _)| *pane == id)
                                .map(|(_, zone)| zone)
                                .unwrap_or(Zone::Center);
                            view.move_to_pane(&drag.tab, id, zone, window, cx);
                            view.drop_zone = None;
                            cx.notify();
                        }
                    }))
                    .child(self.terminal_pane(
                        pane,
                        size(area.width, (area.height - px(TAB_HEIGHT)).max(px(1.))),
                        cx,
                    ))
                    .when(cx.has_active_drag(), |pane| {
                        pane.when_some(
                            self.drop_zone.filter(|(pane, zone)| {
                                *pane == id && !matches!(zone, Zone::Gap(_))
                            }),
                            |pane, (_, zone)| {
                                let (left, top, width, height) = match zone {
                                    Zone::Left => (px(0.), px(0.), area.width / 2., area.height),
                                    Zone::Right => {
                                        (area.width / 2., px(0.), area.width / 2., area.height)
                                    }
                                    Zone::Top => (px(0.), px(0.), area.width, area.height / 2.),
                                    Zone::Bottom => {
                                        (px(0.), area.height / 2., area.width, area.height / 2.)
                                    }
                                    Zone::Center | Zone::Gap(_) => {
                                        (px(0.), px(0.), area.width, area.height)
                                    }
                                };
                                pane.child(
                                    div()
                                        .absolute()
                                        .left(left)
                                        .top(top)
                                        .w(width)
                                        .h(height)
                                        .bg(rgb(SELECTED).opacity(0.5))
                                        .border_1()
                                        .border_color(rgb(ACCENT)),
                                )
                            },
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn pane_divider(
        &self,
        id: u64,
        horizontal: bool,
        origin: Point<Pixels>,
        area: Size<Pixels>,
        extent: Pixels,
        first_min: (f32, f32),
        second_min: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drag = DividerDrag {
            project: cx.entity_id(),
            split: id,
            horizontal,
            grab: Rc::new(Cell::new(px(3.))),
        };
        let available = f32::from(if horizontal { area.width } else { area.height }) - 1.;
        let a = if horizontal { first_min.0 } else { first_min.1 };
        let b = if horizontal {
            second_min.0
        } else {
            second_min.1
        };
        div()
            .id(SharedString::from(format!("pane-divider-{id}")))
            .absolute()
            .left(origin.x + if horizontal { extent - px(3.) } else { px(0.) })
            .top(origin.y + if horizontal { px(0.) } else { extent - px(3.) })
            .w(if horizontal { px(6.) } else { area.width })
            .h(if horizontal { area.height } else { px(6.) })
            .cursor(if horizontal {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        view.panes.tree.set_ratio(id, 0.5);
                        cx.notify();
                    }
                }),
            )
            .on_drag(drag, |drag, position, _, cx| {
                drag.grab.set(if drag.horizontal {
                    position.x
                } else {
                    position.y
                });
                cx.new(|_| drag.clone())
            })
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<DividerDrag>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.project != cx.entity_id() || drag.split != id || available < a + b {
                        return;
                    }
                    let p = event.event.position - event.bounds.origin;
                    let delta = if horizontal { p.x } else { p.y };
                    let ratio = (f32::from(extent + delta - drag.grab.get()))
                        .clamp(a, available - b)
                        / available;
                    view.panes.tree.set_ratio(id, ratio);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(if horizontal { px(3.) } else { px(0.) })
                    .top(if horizontal { px(0.) } else { px(3.) })
                    .w(if horizontal { px(1.) } else { area.width })
                    .h(if horizontal { area.height } else { px(1.) })
                    .bg(rgb(BORDER)),
            )
            .into_any_element()
    }
}
