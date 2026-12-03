use super::*;
use crate::workbench::Connection;
use chrono::TimeZone;

/// `21:27` in the given time zone.
fn clock<Z: TimeZone>(at_ms: u64, zone: &Z) -> Option<String>
where
    Z::Offset: std::fmt::Display,
{
    let at = zone
        .timestamp_millis_opt(i64::try_from(at_ms).ok()?)
        .single()?;
    Some(at.format("%H:%M").to_string())
}

/// What the status bar says about the machine server. Connected says
/// nothing, so the agent summary shows; otherwise the cached summary is never
/// shown as live.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ServerLine {
    pub text: String,
    pub color: u32,
    pub tooltip: Option<String>,
    /// Offer Start server beside the text.
    pub start: bool,
    /// `As of 21:26`, in place of the cached check counts.
    pub as_of: Option<String>,
}

/// `21:27 · lease expired`, `21:27` or nothing, from a matching exit record.
pub(super) fn stopped_at<'a, Z: TimeZone>(
    stop: Option<&'a daemon::ServerStop>,
    zone: &Z,
) -> (Option<String>, Option<&'a str>)
where
    Z::Offset: std::fmt::Display,
{
    (
        stop.and_then(|stop| stop.at_ms)
            .and_then(|at| clock(at, zone)),
        stop.and_then(daemon::ServerStop::short_reason),
    )
}

pub(super) fn server_line<Z: TimeZone>(
    connection: Connection,
    server: Option<&daemon::ServerStatus>,
    zone: &Z,
) -> Option<ServerLine>
where
    Z::Offset: std::fmt::Display,
{
    let as_of = server
        .and_then(|server| server.as_of_ms)
        .and_then(|at| clock(at, zone))
        .map(|time| format!("As of {time}"));
    match connection {
        Connection::Connected => {
            let stop = server.and_then(|server| server.restarted.as_ref())?;
            let text = match stopped_at(Some(stop), zone) {
                (Some(time), Some(reason)) => {
                    format!("Server restarted · stopped {time} ({reason})")
                }
                (Some(time), None) => format!("Server restarted · stopped {time}"),
                _ => "Server restarted".into(),
            };
            Some(ServerLine {
                text,
                color: MUTED,
                ..Default::default()
            })
        }
        Connection::Reconnecting => Some(ServerLine {
            text: "Reconnecting to the server…".into(),
            color: AMBER,
            as_of,
            ..Default::default()
        }),
        Connection::Stopped if server.is_some_and(|server| server.starting) => Some(ServerLine {
            text: "Starting server…".into(),
            color: MUTED,
            as_of,
            ..Default::default()
        }),
        Connection::Stopped => {
            if let Some(line) = server.and_then(|server| server.start_failed.clone()) {
                return Some(ServerLine {
                    text: "Couldn't start the server".into(),
                    color: RED,
                    tooltip: Some(line),
                    start: true,
                    as_of,
                });
            }
            let mut text = "Server stopped".to_owned();
            let (time, reason) = stopped_at(server.and_then(|server| server.stop.as_ref()), zone);
            if let Some(time) = time {
                text.push_str(&format!(" {time}"));
            }
            if let Some(reason) = reason {
                text.push_str(&format!(" · {reason}"));
            }
            Some(ServerLine {
                text,
                color: RED,
                tooltip: None,
                start: true,
                as_of,
            })
        }
    }
}

/// The bar that stands in for the status summary before the board.
const STATUS_LOADING_WIDTH: f32 = 120.;

impl Project {
    pub(super) fn status_controls(&self, cx: &mut Context<Self>) -> Div {
        let controlling = self.state.as_ref().and_then(control_summary);
        let server = server_line(
            self.connection,
            self.daemon_update.server.as_ref(),
            &chrono::Local,
        );
        let start = server.as_ref().is_some_and(|line| line.start);
        let as_of = server.as_ref().and_then(|line| line.as_of.clone());
        let tooltip = server.as_ref().and_then(|line| line.tooltip.clone());
        let live = self.connection == Connection::Connected;
        let endpoint = self.endpoint.url();
        div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .px(px(SPACE_1))
            .child(dock_button(
                "toggle-projects",
                IconName::PanelLeft,
                "Toggle Projects dock",
                self.projects_open,
                &self.icon_tooltips,
                cx.listener(|view, _, window, cx| {
                    view.set_dock(Dock::Projects, !view.projects_open, window, cx)
                }),
            ))
            .child(
                div()
                    .id("server-status")
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .when_some(tooltip, |text, tooltip| {
                        text.tooltip(move |_, cx| {
                            LiveTooltip::build(TooltipText::Name(tooltip.clone()), cx)
                        })
                    })
                    .text_color(rgb(match &server {
                        Some(line) => line.color,
                        None if controlling.is_some() => ACCENT,
                        None => MUTED,
                    }))
                    .when(self.daemon_update.status().is_some(), |line| {
                        line.child(self.update_status(cx))
                    })
                    .when(self.daemon_update.status().is_none(), |line| {
                        let text = match server {
                            Some(line) => Some(line.text),
                            None => self
                                .workspace_ui
                                .attention_notice
                                .filter(|at| at.elapsed() < Duration::from_secs(3))
                                .map(|_| "Nothing needs you".to_owned())
                                .or(controlling)
                                .or_else(|| self.daemon_update.status().map(str::to_owned))
                                .or_else(|| self.state.as_ref().map(agent_summary)),
                        };
                        // Before the board a bar stands in for the summary.
                        match text {
                            Some(text) => line.child(text),
                            None if self.awaiting_server() => line.child(super::skeleton::bar(
                                "server-status-loading",
                                STATUS_LOADING_WIDTH,
                                cx,
                            )),
                            None => line,
                        }
                    }),
            )
            .when(start, |bar| {
                bar.child(
                    Button::new("status-start-server")
                        .ghost()
                        .label("Start server")
                        .accessibility_label("Start the machine server")
                        .h(px(CONTROL))
                        .flex_none()
                        .on_click(move |_, _, cx| {
                            cx.dispatch_action(&crate::workbench::ManageProject {
                                endpoint: endpoint.clone(),
                                operation: "start".into(),
                            })
                        }),
                )
            })
            .child(div().flex_1())
            .when_some(as_of, |bar, as_of| {
                bar.child(
                    div()
                        .id("server-as-of")
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(rgb(MUTED))
                        .child(as_of),
                )
            })
            .children(self.state.as_ref().filter(|_| live).map(|state| {
                div()
                    .id("check-slot-status")
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "Checks: {} running, {} waiting",
                        state.checks.running, state.checks.waiting
                    ))
            }))
            .child(dock_button(
                "toggle-specs",
                IconName::BookOpen,
                "Toggle Specs panel",
                self.specs_open,
                &self.icon_tooltips,
                cx.listener(|view, _, window, cx| {
                    view.set_dock(Dock::Specs, !view.specs_open, window, cx)
                }),
            ))
            .child(dock_button(
                "toggle-changes",
                IconName::Files,
                "Toggle Changes panel",
                self.changes_open,
                &self.icon_tooltips,
                cx.listener(|view, _, window, cx| {
                    view.set_dock(Dock::Changes, !view.changes_open, window, cx)
                }),
            ))
            .child(self.update_details(cx))
    }
}

fn control_summary(state: &State) -> Option<String> {
    let controlling = std::iter::once(&state.root)
        .chain(state.tasks.iter())
        .filter_map(|task| {
            task.controlling.as_ref().map(|app| {
                format!(
                    "{} is controlling {app}",
                    crate::workspaces::workspace_name(task)
                )
            })
        })
        .collect::<Vec<_>>();
    (!controlling.is_empty())
        .then(|| crate::short_text::clip(&controlling.join(" · "), crate::short_text::Limit::Row))
}
fn agent_summary(state: &State) -> String {
    if let Some(controlling) = control_summary(state) {
        return controlling;
    }
    let waiting = state
        .workspaces()
        .filter(|task| crate::workspaces::agent_status(task) == "waiting")
        .count();
    let stuck = state
        .workspaces()
        .filter(|task| crate::workspaces::agent_status(task) == "stuck")
        .count();
    let hibernated = state
        .workspaces()
        .filter(|task| crate::workspaces::agent_status(task) == "hibernated")
        .count();
    let mut summary = format!("{} · {waiting} waiting", state.running_agent_label());
    let changes = state
        .workspaces()
        .filter(|task| {
            !task.settled
                && task.workspace_status.is_source(&task.id)
                && task.workspace_status.needs_you()
                && !matches!(task.workspace_status.key.as_str(), "waiting" | "stuck")
        })
        .count();
    if changes > 0 {
        summary.push_str(&format!(" · {changes} needs you"));
    }
    if stuck > 0 {
        summary.push_str(&format!(" · {stuck} stuck"));
    }
    if hibernated > 0 {
        summary.push_str(&format!(" · {hibernated} hibernated"));
    }
    crate::short_text::clip(&summary, crate::short_text::Limit::Row)
}

#[cfg(test)]
mod tests {
    use super::super::{
        changes_panel::diff_summary,
        specs_panel::{glyph, status_color},
        test_support::{state, task},
    };
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn stopped_names_time_and_reason_only_from_a_matching_record() {
        let zone = chrono::FixedOffset::east_opt(3600).unwrap();
        let at = 1_793_996_820_000; // 2026-11-06T20:27:00Z, 21:27 at +01:00
        let status = |stop: daemon::ServerStop| daemon::ServerStatus {
            connection: daemon::ServerConnection::Stopped,
            stop: Some(stop),
            as_of_ms: Some(at - 60_000),
            starting: false,
            start_failed: None,
            restarted: None,
        };
        let lease = status(daemon::ServerStop {
            at_ms: Some(at),
            reason: Some("lease expired after 60s".into()),
        });
        assert_eq!(
            server_line(Connection::Stopped, Some(&lease), &zone),
            Some(ServerLine {
                text: "Server stopped 21:27 · lease expired".into(),
                color: RED,
                tooltip: None,
                start: true,
                as_of: Some("As of 21:26".into()),
            })
        );
        let signal = status(daemon::ServerStop {
            at_ms: Some(at),
            reason: Some("signal SIGTERM".into()),
        });
        assert_eq!(
            server_line(Connection::Stopped, Some(&signal), &zone)
                .unwrap()
                .text,
            "Server stopped 21:27 · signal SIGTERM"
        );
        let unknown = status(daemon::ServerStop::default());
        assert_eq!(
            server_line(Connection::Stopped, Some(&unknown), &zone)
                .unwrap()
                .text,
            "Server stopped"
        );
        assert_eq!(
            server_line(Connection::Stopped, None, &zone).unwrap().text,
            "Server stopped"
        );
        assert_eq!(
            server_line(Connection::Reconnecting, None, &zone),
            Some(ServerLine {
                text: "Reconnecting to the server…".into(),
                color: AMBER,
                ..Default::default()
            })
        );
        assert!(
            !server_line(Connection::Reconnecting, Some(&lease), &zone)
                .unwrap()
                .start,
            "never offers a start while the pid is alive"
        );
        assert_eq!(server_line(Connection::Connected, None, &zone), None);
    }

    #[test]
    fn starting_failure_and_the_restarted_notice_have_their_own_lines() {
        let zone = chrono::FixedOffset::east_opt(3600).unwrap();
        let at = 1_793_996_820_000;
        let stop = daemon::ServerStop {
            at_ms: Some(at),
            reason: Some("lease expired after 60s".into()),
        };
        let mut server = daemon::ServerStatus {
            connection: daemon::ServerConnection::Stopped,
            stop: Some(stop.clone()),
            as_of_ms: Some(at - 60_000),
            starting: true,
            start_failed: None,
            restarted: None,
        };
        let starting = server_line(Connection::Stopped, Some(&server), &zone).unwrap();
        assert_eq!(starting.text, "Starting server…");
        assert!(!starting.start, "one start at a time");
        server.starting = false;
        server.start_failed = Some("treadle: No space left on device (os error 28)".into());
        let failed = server_line(Connection::Stopped, Some(&server), &zone).unwrap();
        assert_eq!(failed.text, "Couldn't start the server");
        assert_eq!(
            failed.tooltip.as_deref(),
            Some("treadle: No space left on device (os error 28)")
        );
        assert!(failed.start, "the button stays to try again");
        let restarted = daemon::ServerStatus {
            connection: daemon::ServerConnection::Connected,
            stop: None,
            as_of_ms: None,
            starting: false,
            start_failed: None,
            restarted: Some(stop),
        };
        assert_eq!(
            server_line(Connection::Connected, Some(&restarted), &zone),
            Some(ServerLine {
                text: "Server restarted · stopped 21:27 (lease expired)".into(),
                color: MUTED,
                ..Default::default()
            })
        );
        let unknown = daemon::ServerStatus {
            restarted: Some(daemon::ServerStop::default()),
            ..restarted
        };
        assert_eq!(
            server_line(Connection::Connected, Some(&unknown), &zone)
                .unwrap()
                .text,
            "Server restarted"
        );
    }

    #[gpui_kit::test]
    fn before_state_the_status_bar_specs_and_changes_show_loading_views(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, test::TestWindowExt as _};
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    div()
                        .flex()
                        .flex_col()
                        .child(div().h(px(STATUS_HEIGHT)).child(view.status_controls(cx)))
                        .child(
                            div()
                                .w(px(INSPECTOR_WIDTH))
                                .h(px(200.))
                                .child(view.specs(window, cx)),
                        )
                        .child(
                            div()
                                .w(px(INSPECTOR_WIDTH))
                                .h(px(200.))
                                .child(view.changes(cx)),
                        )
                })
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/tmp/treadle-status-loading.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            project = Some(view.clone());
            let host = cx.new(|_| Host(view));
            Root::new(host, window, cx)
        });
        let project = project.unwrap();
        let shown = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                [
                    "server-status-loading",
                    "specs-loading",
                    "spec-graph-loading",
                    "changes-loading",
                    "diff-summary",
                    "status-start-server",
                ]
                .into_iter()
                .filter(|id| {
                    window
                        .try_find(*id)
                        .inspect(|loading| {
                            if id.ends_with("-loading") && *id != "server-status-loading" {
                                assert_eq!(loading.role(), Some(Role::Status), "{id}");
                                assert_eq!(loading.label(), Some("Loading"), "{id}");
                            }
                        })
                        .is_some()
                })
                .collect::<Vec<_>>()
            })
            .unwrap()
        };
        let empty_diff = || -> daemon::Diff {
            serde_json::from_value(serde_json::json!({
                "stat": {"files": 0, "insertions": 0, "deletions": 0},
                "files": []
            }))
            .unwrap()
        };
        assert_eq!(
            shown(cx),
            ["server-status-loading", "specs-loading", "changes-loading"]
        );
        // A diff that lands before the board still says nothing yet.
        project.update(cx, |view, cx| {
            view.diff = Some(empty_diff());
            view.spec_expansion.set_graph(true);
            cx.notify();
        });
        assert_eq!(
            shown(cx),
            [
                "server-status-loading",
                "spec-graph-loading",
                "changes-loading"
            ]
        );
        // A stop before state: nothing loads, and Start server stays.
        project.update(cx, |view, cx| {
            view.connection = Connection::Stopped;
            view.daemon_update.server = Some(daemon::ServerStatus {
                connection: daemon::ServerConnection::Stopped,
                stop: Some(Default::default()),
                as_of_ms: None,
                starting: false,
                start_failed: None,
                restarted: None,
            });
            cx.notify();
        });
        assert_eq!(shown(cx), ["status-start-server"]);
        project.update(cx, |view, cx| {
            view.connection = Connection::Connected;
            view.daemon_update.server = None;
            view.spec_expansion.set_graph(false);
            view.state = Some(state(vec![], vec![task("t1", "")]));
            view.diff = None;
            cx.notify();
        });
        assert_eq!(
            shown(cx),
            [] as [&str; 0],
            "a loaded board keeps its own Loading changes… while the diff comes"
        );
        project.update(cx, |view, cx| {
            view.diff = Some(empty_diff());
            cx.notify();
        });
        assert_eq!(shown(cx), ["diff-summary"], "a real empty diff");
    }

    /// The review fixture's case: a dead server pid that kill(pid, 0) still
    /// finds (unreaped), on a project without a lease. Every surface must
    /// still say Stopped.
    #[gpui_kit::test]
    fn a_dead_server_without_a_lease_is_stopped_on_every_surface(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::base::Root;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let run = std::env::temp_dir().join(format!(
            "treadle-unleased-stop-{}-{}",
            std::process::id(),
            crate::workspace_report::now_ms()
        ));
        std::fs::create_dir_all(&run).unwrap();
        let socket = run.join("treadle.sock");
        let mut server = daemon::test_zombie();
        std::fs::write(
            run.join("server.json"),
            serde_json::json!({"pid":server.id(),"socket":socket}).to_string(),
        )
        .unwrap();
        std::fs::write(
            run.join("last-exit.json"),
            serde_json::json!({"pid":server.id(),"build_id":"b",
                "reason":"lease expired after 60s","at_ms":1_793_996_820_000u64})
            .to_string(),
        )
        .unwrap();
        let endpoint = Endpoint::unix(&socket).project("one");
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint.clone(), None, None, window, cx);
                view.state = Some(state(vec![], vec![task("t1", "")]));
                view.sync_connection(&daemon::StatePollHealth::default(), false, window, cx);
                assert_eq!(view.connection, Connection::Stopped);
                let line = server_line(
                    view.connection,
                    view.daemon_update.server.as_ref(),
                    &chrono::Local,
                )
                .unwrap();
                assert!(line.text.starts_with("Server stopped "), "{}", line.text);
                assert!(line.text.ends_with(" · lease expired"), "{}", line.text);
                assert!(line.start);
                assert_eq!(view.connection.badge(), Some(RED));
                assert!(
                    super::super::commands::project_commands(true, view.connection, true)
                        .contains(&("start-server", "Start server"))
                );
                view
            });
            Root::new(project, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| window.remove_window())
            .unwrap();
        server.wait().unwrap();
        let _ = std::fs::remove_dir_all(run);
    }

    #[gpui_kit::test]
    fn sidebar_badge_status_bar_and_project_menu_read_one_server_state(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::base::Root;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let endpoint = Endpoint::unix("/tmp/treadle-one-server-state-test.sock").project("one");
        let stop = daemon::ServerStop {
            at_ms: Some(1_793_996_820_000),
            reason: Some("lease expired after 60s".into()),
        };
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint.clone(), None, None, window, cx);
                let mut running = task("t1", "");
                running.agent = Some("codex".into());
                running.has_terminal = true;
                running.status = "working".into();
                view.state = Some(state(vec![], vec![running]));
                for (lease, connection, line, badge, start) in [
                    (
                        daemon::ServerConnection::Connected,
                        Connection::Connected,
                        None,
                        None,
                        false,
                    ),
                    (
                        daemon::ServerConnection::Reconnecting,
                        Connection::Reconnecting,
                        Some("Reconnecting to the server…"),
                        None,
                        false,
                    ),
                    (
                        daemon::ServerConnection::Stopped,
                        Connection::Stopped,
                        Some("Server stopped "),
                        Some(RED),
                        true,
                    ),
                ] {
                    daemon::set_test_server_state(&endpoint, Some((lease, stop.clone())));
                    view.sync_connection(&daemon::StatePollHealth::default(), false, window, cx);
                    assert_eq!(view.connection, connection);
                    let shown = server_line(
                        view.connection,
                        view.daemon_update.server.as_ref(),
                        &chrono::Local,
                    );
                    match line {
                        None => assert_eq!(shown, None),
                        Some(prefix) => {
                            let shown = shown.unwrap().text;
                            assert!(shown.starts_with(prefix), "{shown}");
                            assert!(!shown.contains("running agent"), "{shown}");
                        }
                    }
                    if connection == Connection::Stopped {
                        assert!(
                            server_line(
                                view.connection,
                                view.daemon_update.server.as_ref(),
                                &chrono::Local
                            )
                            .unwrap()
                            .text
                            .ends_with(" · lease expired")
                        );
                    }
                    assert_eq!(view.connection.badge(), badge);
                    for new_workspace in [true, false] {
                        assert_eq!(
                            super::super::commands::project_commands(
                                new_workspace,
                                view.connection,
                                true
                            )
                            .contains(&("start-server", "Start server")),
                            start
                        );
                    }
                }
                view
            });
            Root::new(project, window, cx)
        });
        daemon::set_test_server_state(&endpoint, None);
        cx.update_window(window.into(), |_, window, cx| window.remove_window())
            .unwrap();
    }

    #[test]
    fn reviewers_count_as_running_and_changes_need_attention() {
        let mut state = state(vec![], vec![task("t1", ""), task("r1", "")]);
        for task in &mut state.tasks {
            task.agent = Some("codex".into());
            task.has_terminal = true;
            task.status = "working".into();
        }
        state.tasks[0].status = "done".into();
        state.tasks[0].phase = "changes".into();
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("changes");
        state.tasks[1].review_of = Some("t1".into());
        assert!(agent_summary(&state).contains("2 running agents"));
        assert!(agent_summary(&state).contains("1 needs you"));
        assert_eq!(crate::workspaces::project_activity(&state).needs_you, 1);
    }

    #[test]
    fn request_plans_are_in_the_needs_you_count() {
        let mut state = state(vec![], vec![task("t1", ""), task("t2", "")]);
        state.tasks[0].phase = "plan_pending".into();
        state.tasks[0].workspace_status =
            crate::workspace_status::WorkspaceStatus::new("plan_pending");
        state.tasks[1].phase = "no_plan".into();
        state.tasks[1].workspace_status = crate::workspace_status::WorkspaceStatus::new("no_plan");
        assert!(agent_summary(&state).contains("2 needs you"));
    }

    #[test]
    fn merge_attention_counts_the_branch_once_and_active_resolution_is_work() {
        let mut state = state(vec![], vec![task("t1", ""), task("t2", "")]);
        state.tasks[1].workspace = Some("t1".into());
        for task in &mut state.tasks {
            task.agent = Some("codex".into());
            task.status = "working".into();
            task.has_terminal = true;
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        }
        assert!(!agent_summary(&state).contains("needs you"));
        for key in ["conflicts", "check_failed", "held"] {
            state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new(key);
            state.tasks[0].workspace_status.source_task = Some("t1".into());
            assert!(agent_summary(&state).contains("1 needs you"));
            assert_eq!(crate::workspaces::project_activity(&state).needs_you, 1);
        }
    }

    #[test]
    fn summaries_have_correct_pluralization_and_comma_spacing() {
        let stat = |files| daemon::DiffStat {
            files,
            insertions: 0,
            deletions: 0,
        };
        assert_eq!(diff_summary(&stat(0)), "+0 −0, 0 files");
        assert_eq!(diff_summary(&stat(1)), "+0 −0, 1 file");
        assert_eq!(diff_summary(&stat(2)), "+0 −0, 2 files");
        let mut state = state(Vec::new(), vec![task("t1", "")]);
        state.root.has_terminal = true;
        state.root.agent = Some("claude".into());
        state.tasks[0].status = "waiting".into();
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(agent_summary(&state), "1 running agent · 1 waiting");
        state.root.progress = daemon::Progress {
            done: 488,
            total: 490,
        };
        assert!(!agent_summary(&state).contains("steps"));
        assert!(!agent_summary(&state).contains("488/490"));
    }

    #[test]
    fn controlling_names_the_agent_and_app() {
        let mut state = state(vec![], vec![task("t52", "")]);
        state.tasks[0].controlling = Some("Treadle (fixture)".into());
        state.tasks[0].branch = Some("treadle/report-pages".into());
        assert_eq!(
            agent_summary(&state),
            "report-pages is controlling Treadle (fixture)"
        );
    }
    #[test]
    fn new_statuses_have_distinct_glyphs_and_summary_counts() {
        let mut state = state(vec![], vec![task("t1", ""), task("t2", ""), task("t3", "")]);
        state.tasks[0].status = "stuck".into();
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("stuck");
        state.tasks[1].status = "hibernated".into();
        state.tasks[1].workspace_status =
            crate::workspace_status::WorkspaceStatus::new("hibernated");
        state.tasks[2].status = "hibernated".into();
        state.tasks[2].workspace_status =
            crate::workspace_status::WorkspaceStatus::new("hibernated");
        assert!(agent_summary(&state).contains("1 stuck · 2 hibernated"));
        assert_eq!(status_color("stuck"), AMBER);
        assert_ne!(glyph("stuck"), glyph("draft"));
        assert_ne!(glyph("hibernated"), glyph("draft"));
    }
}
