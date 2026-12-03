//! One Sessions table over independently polled projects.

use super::*;

pub struct Closed;
pub struct Sessions {
    pub opened: bool,
    sources: Vec<(String, Entity<Panels>)>,
    filter: Filter,
    focus: FocusHandle,
    scroll: ScrollHandle,
    watches: Vec<Subscription>,
    bulk_confirm: Option<Vec<(Entity<Panels>, String, String)>>,
    memory_open: bool,
    memory_focus: FocusHandle,
}
impl EventEmitter<Closed> for Sessions {}

fn merged_rows<'a>(
    sources: impl Iterator<Item = (&'a str, &'a State)>,
    filter: Filter,
) -> Vec<(String, TaskInfo)> {
    let mut rows: Vec<_> = sources
        .flat_map(|(project, state)| {
            sorted_tasks(state, filter)
                .into_iter()
                .map(move |task| (project.to_owned(), task.clone()))
        })
        .collect();
    rows.sort_by(|a, b| {
        if filter == Filter::NeedsYou {
            return a
                .1
                .need_since
                .unwrap_or(u64::MAX)
                .cmp(&b.1.need_since.unwrap_or(u64::MAX))
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.id.cmp(&b.1.id));
        }
        status_rank(&a.1)
            .cmp(&status_rank(&b.1))
            .then_with(|| a.1.last_progress_at.cmp(&b.1.last_progress_at))
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    rows
}

impl Sessions {
    /// One ⚠ after the Sessions title, naming each failing project.
    fn sessions_error(&self, cx: &App) -> Option<crate::ui::kit::ErrorMark> {
        let text = self
            .sources
            .iter()
            .filter_map(|(key, source)| {
                let view = source.read(cx);
                view.error
                    .as_ref()
                    .or(view.command_error.as_ref())
                    .map(|error| format!("{key}: {error}"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then(|| crate::ui::kit::ErrorMark::new("all-sessions-error", text))
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            opened: false,
            sources: Vec::new(),
            filter: Filter::All,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            watches: Vec::new(),
            bulk_confirm: None,
            memory_open: false,
            memory_focus: cx.focus_handle(),
        }
    }
    pub fn set_sources(&mut self, sources: Vec<(String, Entity<Panels>)>, cx: &mut Context<Self>) {
        self.watches = sources
            .iter()
            .map(|(_, source)| cx.observe(source, |_, _, cx| cx.notify()))
            .collect();
        self.sources = sources;
        cx.notify();
    }
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = !self.opened;
        if self.opened {
            self.focus.focus(window, cx);
        } else {
            self.memory_open = false;
            cx.emit(Closed);
        }
        cx.notify();
    }
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.opened = false;
        self.bulk_confirm = None;
        self.memory_open = false;
        cx.notify();
    }
}

impl Render for Sessions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut running = 0;
        let mut frozen = 0;
        let mut targets = 0;
        for (_, source) in &self.sources {
            let source = source.read(cx);
            if let Some(snapshot) = &source.snapshot {
                running += snapshot
                    .state
                    .workspaces()
                    .filter(|task| {
                        task.agent.as_deref().is_some_and(|agent| agent != "shell")
                            && task.agent_running()
                    })
                    .count();
                frozen += snapshot.totals.hibernated;
                targets += finished_targets(&snapshot.state).len();
            }
        }
        let usage = usage::combined(self.sources.iter().map(|(_, source)| {
            let source = source.read(cx);
            (
                &source.endpoint,
                source
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.totals.usage.as_ref()),
            )
        }));
        let memory = usage::popover(usage, self.memory_open, &self.memory_focus, {
            let owner = cx.weak_entity();
            move |open, _, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.memory_open = open;
                    cx.notify();
                });
            }
        });
        let rows = merged_rows(
            self.sources.iter().filter_map(|(key, source)| {
                source
                    .read(cx)
                    .snapshot
                    .as_ref()
                    .map(|snapshot| (key.as_str(), &snapshot.state))
            }),
            self.filter,
        );
        let mut table = div().w_full().min_w_0().flex().flex_col().child(
            div()
                .h(px(ROW))
                .flex_none()
                .flex()
                .items_center()
                .bg(rgb(TAB_BAR))
                .text_color(rgb(MUTED))
                .children(
                    [
                        ("Project", 4.),
                        ("Workspace", 7.),
                        ("Agent / profile", 5.),
                        ("Status", 4.),
                        ("Last progress", 4.),
                        ("RSS", 3.),
                        ("CPU", 3.),
                        ("Approval", 3.),
                    ]
                    .map(|(name, width)| cell(name, width)),
                )
                .child(
                    div()
                        .w(px(ACTION_WIDTH))
                        .flex_none()
                        .px(px(SPACE_2))
                        .child("Actions"),
                ),
        );
        for (key, task) in rows {
            if let Some((_, source)) = self.sources.iter().find(|(project, _)| project == &key) {
                let row = source.update(cx, |view, cx| {
                    let now = crate::workspace_report::now_ms();
                    let mut group = div();
                    if has_agent_session(&task) {
                        group = group.child(view.row(&task, None, now, cx));
                    }
                    for shell in &task.shells {
                        group = group.child(view.row(&task, Some(shell), now, cx));
                    }
                    group
                });
                table = table.child(
                    div()
                        .id(SharedString::from(format!("{key}:{}", task.id)))
                        .child(row),
                );
            }
        }
        let names = self
            .bulk_confirm
            .as_ref()
            .map(|targets| targets.iter().map(|(_, _, name)| name.clone()).collect())
            .unwrap_or_default();
        let owner = cx.weak_entity();
        let confirm = owner.clone();
        let bulk = hibernate_confirmation(
            Button::new("hibernate-finished-all")
                .outline()
                .label(format!("Hibernate finished ({targets})"))
                .h(px(ROW))
                .disabled(targets == 0),
            names,
            self.bulk_confirm.is_some(),
            move |open, _, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.bulk_confirm = if open {
                        let mut targets = Vec::new();
                        for (_, source) in &view.sources {
                            if let Some(snapshot) = &source.read(cx).snapshot {
                                targets.extend(finished_targets(&snapshot.state).iter().map(
                                    |task| {
                                        (
                                            source.clone(),
                                            task.id.clone(),
                                            crate::workspaces::workspace_name(task).to_owned(),
                                        )
                                    },
                                ));
                            }
                        }
                        Some(targets)
                    } else {
                        None
                    };
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = confirm.update(cx, |view, cx| {
                    if let Some(targets) = view.bulk_confirm.take() {
                        for (_, source) in &view.sources {
                            let ids = targets
                                .iter()
                                .filter(|(target, _, _)| target.entity_id() == source.entity_id())
                                .map(|(_, id, _)| id.clone())
                                .collect::<Vec<_>>();
                            if !ids.is_empty() {
                                source.update(cx, |view, cx| view.bulk_selected(&ids, cx));
                            }
                        }
                    }
                    cx.notify();
                });
            },
        );
        div().size_full().flex().flex_col().overflow_hidden().occlude().bg(rgb(PANEL)).text_color(rgb(TEXT)).text_size(px(UI_TEXT))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| { if event.keystroke.key == "escape" && !view.memory_open { view.close(cx); cx.emit(Closed); cx.stop_propagation(); } }))
            .child(div().p(px(SPACE_3)).child(div().flex().items_center().gap(px(SPACE_1)).child("Sessions").children(self.sessions_error(cx))).child(div().flex().flex_wrap().items_center().text_size(px(SMALL_TEXT)).text_color(rgb(MUTED)).child(memory).child(format!(" · {running} running agents · {frozen} hibernated · {} projects",self.sources.len()))))
            .child(div().flex().flex_wrap().items_center().gap(px(SPACE_1)).px(px(SPACE_2)).pb(px(SPACE_2))
                .children([(Filter::All,"All"),(Filter::NeedsYou,"Needs you"),(Filter::Stuck,"Stuck"),(Filter::Finished,"Finished"),(Filter::Hibernated,"Hibernated"),(Filter::Merged,"Merged")].map(|(filter,name)| Button::new(name).ghost().label(name).selected(self.filter==filter).h(px(ROW)).px(px(SPACE_2)).on_click(cx.listener(move |view,_,_,cx| {view.filter=filter;cx.notify();}))))
                .child(div().flex_1())
                .child(bulk))
            .child(div().id("all-sessions-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(table))
            .child(div().p(px(SPACE_2)).text_size(px(DETAIL_TEXT)).text_color(rgb(MUTED)).child("Codex shares an app-server outside its process tree; RSS may under-report use. Esc closes this view."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn usage_totals_accept_old_and_unavailable_servers() {
        for wire in [r#"{"rss_mb":42}"#, r#"{"rss_mb":42,"usage":null}"#] {
            let totals: Totals = serde_json::from_str(wire).unwrap();
            assert!(totals.usage.is_none());
            assert_eq!(totals.rss_mb, 42.);
        }
    }

    #[gpui_kit::test]
    fn sessions_memory_uses_whole_total_and_reveals_groups(cx: &mut TestAppContext) {
        use gpui_kit::{base::Root, test::TestWindowExt as _};
        let mut wire: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        wire["totals"] = serde_json::json!({
            "rss_mb": 400.,
            "usage": {
                "server_rss_mb": 128., "pty_hosts": {"count": 2, "rss_mb": 64.},
                "agents_rss_mb": 400., "shells_rss_mb": 100., "checks_rss_mb": 50.,
                "leftover_hosts": {"count": 1, "rss_mb": 16.},
                "total_rss_mb": 758., "approximate": true
            }
        });
        let snapshot: Snapshot = serde_json::from_value(wire).unwrap();
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut view = None;
        let mut panels = None;
        let window = cx.open_window(size(px(960.), px(600.)), |window, cx| {
            let source = cx.new(|cx| {
                let mut view = Panels::new(
                    Endpoint::unix("/tmp/sessions-usage-test.sock").project("a"),
                    window,
                    cx,
                );
                view.snapshot = Some(snapshot);
                view
            });
            panels = Some(source.clone());
            let sessions = cx.new(|cx| {
                let mut view = Sessions::new(cx);
                view.opened = true;
                view.set_sources(vec![("a".into(), source)], cx);
                view
            });
            view = Some(sessions.clone());
            Root::new(sessions, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("usage-leftover-hosts").is_none());
            assert_eq!(
                window.find("sessions-memory").label(),
                Some("Treadle memory: ~758 MB RSS")
            );
            window.click("sessions-memory", cx);
            window.render_frame(cx);
            for (id, expected) in [
                ("usage-server", "Server: 128 MB"),
                ("usage-pty-hosts", "PTY hosts · 2: 64 MB"),
                ("usage-agents", "Agents: ~400 MB"),
                ("usage-shells", "Shells and Run: 100 MB"),
                ("usage-checks", "Checks: 50 MB"),
                ("usage-leftover-hosts", "Leftover hosts · 1: 16 MB"),
            ] {
                assert_eq!(window.find(id).label(), Some(expected));
            }
        })
        .unwrap();
        let view = view.unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(!view.read(cx).memory_open);
            assert!(view.read(cx).opened, "Escape dismisses the breakdown first");
            assert!(window.try_find("usage-leftover-hosts").is_none());
        })
        .unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(view.read(cx).memory_open, "focus returns to the total");
            panels.unwrap().update(cx, |panel, cx| {
                let usage = panel
                    .snapshot
                    .as_mut()
                    .unwrap()
                    .totals
                    .usage
                    .as_mut()
                    .unwrap();
                usage.leftover_hosts.count = 0;
                usage.leftover_hosts.rss_mb = 0.;
                usage.total_rss_mb -= 16.;
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("usage-leftover-hosts").is_none());
            assert_eq!(
                window.find("sessions-memory").label(),
                Some("Treadle memory: ~742 MB RSS")
            );
        })
        .unwrap();
    }
    #[test]
    fn needs_you_uses_oldest_daemon_need_across_projects() {
        let mut a: State =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        a.tasks.truncate(1);
        a.root.workspace_status = crate::workspace_status::WorkspaceStatus::default();
        a.root.activity_status = Some("idle".into());
        a.tasks[0].need_id = Some("a-need".into());
        a.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        a.tasks[0].need_since = Some(20);
        let mut b = a.clone();
        b.tasks[0].need_since = Some(10);
        b.tasks[0].status = "setup_failed".into();
        b.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("setup_failed");
        let rows = merged_rows([("a", &a), ("b", &b)].into_iter(), Filter::NeedsYou);
        assert_eq!(
            rows.iter()
                .map(|(project, _)| project.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
    }
    #[test]
    fn sessions_merge_two_projects_without_confusing_their_task_ids() {
        let mut a: State =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        a.tasks.truncate(1);
        a.tasks[0].status = "waiting".into();
        a.tasks[0].activity_status = Some("waiting".into());
        a.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        let mut b = a.clone();
        b.repo = "/repo/b".into();
        b.tasks[0].status = "working".into();
        b.tasks[0].activity_status = Some("working".into());
        b.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        let rows = merged_rows([("a", &a), ("b", &b)].into_iter(), Filter::All);
        assert_eq!(
            rows.iter()
                .filter(|(_, task)| task.id == "t1")
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(
            merged_rows([("a", &a), ("b", &b)].into_iter(), Filter::NeedsYou).len(),
            1
        );
    }

    #[test]
    fn merged_filter_lists_only_merged_owners_from_each_project() {
        let mut a: State =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        a.tasks.truncate(1);
        let mut b = a.clone();
        a.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("merged");
        a.tasks[0].workspace_status.gate = crate::workspace_status::Gate::Merged;
        let mut guest = a.tasks[0].clone();
        guest.id = "guest".into();
        guest.workspace = Some(a.tasks[0].id.clone());
        a.tasks.push(guest);
        b.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        let rows = merged_rows([("a", &a), ("b", &b)].into_iter(), Filter::Merged);
        assert_eq!(
            rows.iter()
                .map(|(key, task)| (key.as_str(), task.id.as_str()))
                .collect::<Vec<_>>(),
            [("a", "t1")]
        );
    }

    #[test]
    fn guest_agent_sessions_keep_their_project_identity() {
        let mut a: State =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        a.tasks.truncate(1);
        let mut child = a.tasks[0].clone();
        child.id = "child".into();
        child.workspace = Some(a.tasks[0].id.clone());
        child.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        a.tasks.push(child);
        let b = a.clone();
        let rows = merged_rows([("a", &a), ("b", &b)].into_iter(), Filter::All);
        assert_eq!(
            rows.iter()
                .map(|(key, task)| (key.as_str(), task.id.as_str()))
                .filter(|(_, id)| *id != "root")
                .collect::<Vec<_>>(),
            [("a", "child"), ("b", "child"), ("a", "t1"), ("b", "t1")]
        );
        assert_eq!(
            merged_rows([("a", &a), ("b", &b)].into_iter(), Filter::NeedsYou)
                .iter()
                .map(|(key, task)| (key.as_str(), task.id.as_str()))
                .collect::<Vec<_>>(),
            [("a", "child"), ("b", "child")]
        );
    }
}
