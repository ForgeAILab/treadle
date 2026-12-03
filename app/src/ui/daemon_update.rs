use super::*;
use crate::project_store::{self, Update};

pub(super) const RESTARTED: &str = "Restarted the machine server after an update";

#[derive(Default)]
pub(super) struct Notice {
    pub enabled: bool,
    pub restarting: bool,
    pub failed: bool,
    available: bool,
    busy_agents: usize,
    dismissed: bool,
    restarted_at: Option<Instant>,
    observation: Option<daemon::ServerUpdate>,
    details: bool,
    fixture_seen: bool,
    /// The machine server as last observed; the status bar reads it.
    pub server: Option<daemon::ServerStatus>,
    pub server_popup_open: bool,
}

impl Notice {
    pub(super) fn seed_fixture(&mut self, state: &mut State) -> bool {
        if std::env::var_os("TREADLE_FIXTURE_RUN").is_none() {
            return false;
        }
        let Ok(phase) = std::env::var("TREADLE_FIXTURE_UPDATE") else {
            return false;
        };
        if !matches!(
            phase.as_str(),
            "ready" | "blocked" | "waiting_checks" | "attaching" | "failed" | "unsupported"
        ) {
            return false;
        }
        self.enabled = true;
        state.build_id = Some("fixture-previous-build".into());
        state.server_busy_agents = Some(24);
        state.update = Some(daemon::ServerUpdate {
            capabilities: vec![if phase == "unsupported" { "future-handoff" } else { "pty-host-handoff-v1" }.into()], phase: phase.clone(), compatible: phase == "ready",
            handoff_id: matches!(phase.as_str(), "waiting_checks" | "attaching" | "failed").then(|| "fixture-handoff".into()),
            blockers: match phase.as_str() { "blocked" | "waiting_checks" => vec!["A check in sample-app is still draining its final output.".into()], "failed" => vec!["The replacement could not attach host fixture-host. Its children remain running.".into()], _ => vec![] },
            hosts: 2, attached_hosts: if phase == "failed" { 1 } else { 2 }, live_terminals: 24,
            host_builds: vec!["fixture-host-A".into(), "fixture-host-B".into()], ..Default::default()
        });
        if !self.fixture_seen {
            self.details = std::env::var_os("TREADLE_FIXTURE_UPDATE_DETAILS").is_some();
            self.fixture_seen = true;
        }
        true
    }
    /// Keeps the latest machine server status; true when it changed.
    pub fn observe_server(&mut self, server: Option<daemon::ServerStatus>) -> bool {
        if self.server == server {
            return false;
        }
        self.server = server;
        true
    }

    pub fn attached(&mut self, update: Update) {
        self.restarting = false;
        self.failed = false;
        self.available = update == Update::Available;
        self.dismissed = update == Update::Later;
        self.restarted_at = (update == Update::Restarted).then(Instant::now);
    }

    pub fn observe(&mut self, state: &State) -> bool {
        // Polling includes the first successful response after wake, even for
        // projects in the background and short sleeps with no activation event.
        self.observation = state.update.clone().filter(daemon::ServerUpdate::supported);
        let pending = state
            .update
            .as_ref()
            .is_some_and(daemon::ServerUpdate::pending);
        if project_store::update(state) == Update::Current && !pending {
            self.available = false;
            return false;
        }
        self.available = true;
        self.busy_agents = state
            .server_busy_agents
            .unwrap_or_else(|| project_store::busy_count(state));
        self.enabled
            && !self.restarting
            && !self.dismissed
            && !self.failed
            && match &self.observation {
                Some(update) => {
                    update.can_prepare()
                        || update.supported()
                            && matches!(update.phase.as_str(), "prepared" | "attaching")
                }
                None => false,
            }
    }

    pub fn visible(&self) -> bool {
        self.enabled && self.available && !self.dismissed
    }

    pub(super) fn updating(&self) -> bool {
        self.observation
            .as_ref()
            .is_none_or(|update| update.phase != "failed")
            && (self.restarting
                || self
                    .observation
                    .as_ref()
                    .is_some_and(daemon::ServerUpdate::pending))
    }

    pub(super) fn show_details(&mut self) {
        self.server_popup_open = false;
        self.details = true;
    }

    pub fn status(&self) -> Option<&'static str> {
        if let Some(update) = &self.observation {
            return match update.phase.as_str() {
                "waiting_checks" => Some("Waiting for checks…"),
                "prepared" => Some("Preparing server update…"),
                "detaching" => Some("Updating server…"),
                "attaching" => Some("Reattaching terminals…"),
                "failed" => Some("Server update needs attention"),
                _ if self.restarting => Some("Updating server…"),
                _ => None,
            };
        }
        if self.restarting {
            Some("Restarting machine server…")
        } else {
            self.restarted_at
                .filter(|at| at.elapsed() < Duration::from_secs(5))
                .map(|_| RESTARTED)
        }
    }

    fn action(&self) -> (&'static str, &'static str) {
        if self.observation.is_some() {
            (
                "Update server",
                "Update the machine server and keep compatible agents running",
            )
        } else {
            (
                "Restart now",
                "Restart the machine server and pause its agents",
            )
        }
    }

    fn can_update(&self) -> bool {
        !self.updating()
            && !self.restarting
            && self.observation.as_ref().is_none_or(|update| {
                update.can_prepare()
                    || update.supported()
                        && matches!(update.phase.as_str(), "prepared" | "attaching" | "failed")
            })
    }

    fn message(&self) -> String {
        match &self.observation {
            Some(update) if update.can_prepare() => "Update the server; agents keep running".into(),
            Some(update) => match update.phase.as_str() {
                "failed" => "Server update needs attention",
                "prepared" | "detaching" | "attaching" => {
                    "Updating the server; reconnecting terminals"
                }
                _ => "Server update is waiting",
            }
            .into(),
            None => format!(
                "Restart the server to update; this pauses {} agents",
                self.busy_agents
            ),
        }
    }

    fn detail(&self) -> String {
        let Some(update) = &self.observation else {
            return format!(
                "This server requires an interrupting restart. {} busy agents will resume their saved conversations. Shell commands may end.",
                self.busy_agents
            );
        };
        let mut detail = format!(
            "Phase: {}\nHosts attached: {} of {}\nLive terminals: {}",
            update.phase, update.attached_hosts, update.hosts, update.live_terminals
        );
        if !update.host_builds.is_empty() {
            detail.push_str(&format!("\nHost builds: {}", update.host_builds.join(", ")));
        }
        if update.rotation_deferred {
            detail.push_str("\nThe next host build waits for an old generation to finish.");
        }
        for blocker in &update.blockers {
            detail.push_str(&format!("\n{blocker}"));
        }
        if !update.closed_when_idle.is_empty() {
            detail.push_str(&format!("\n{} terminals closed after 60 minutes without output while disconnected. Agents can wake in their saved conversations; shells and Run tabs stay closed until started.", update.closed_when_idle.len()));
        }
        detail
    }
}

impl Project {
    pub(super) fn update_banner(&self, cx: &mut Context<Self>) -> Div {
        div()
            .h(px(ROW * 2.))
            .when(self.managed && self.projects_open, |banner| {
                banner.ml(px(self.live_panel_widths.0))
            })
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .px(px(SPACE_3))
            .py(px(SPACE_1))
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .text_size(px(SMALL_TEXT))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(self.daemon_update.message()),
            )
            .child(
                Button::new("server-update-details")
                    .ghost()
                    .label("Details")
                    .accessibility_label("Show server update details")
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.daemon_update.show_details();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("restart-updated-daemon")
                    .ghost()
                    .label(self.daemon_update.action().0)
                    .accessibility_label(self.daemon_update.action().1)
                    .disabled(!self.daemon_update.can_update())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectEvent::RestartUpdated))),
            )
            .child(
                Button::new("defer-daemon-update")
                    .ghost()
                    .label("Later")
                    .accessibility_label("Defer the server update until the next app launch")
                    .disabled(
                        self.daemon_update.restarting
                            || self.daemon_update.observation.as_ref().is_some_and(|u| {
                                matches!(u.phase.as_str(), "detaching" | "attaching" | "failed")
                            }),
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        let Some(path) = view.path.clone() else {
                            return;
                        };
                        let endpoint = view.endpoint.clone();
                        let observation = view.daemon_update.observation.clone();
                        let result = crate::settings::background(move || {
                            project_store::defer_update(&path, &endpoint, observation.as_ref())
                        });
                        view.daemon_update.dismissed = true;
                        cx.spawn(async move |view, cx| {
                            if let Ok(Err(error)) = result.recv().await {
                                let _ = view.update(cx, |view, cx| {
                                    view.daemon_update.dismissed = false;
                                    view.command_error = Some(error);
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                        cx.notify();
                    })),
            )
    }

    pub(super) fn update_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        gpui_cn::Dialog::new("server-update-dialog")
            .open(self.daemon_update.details)
            .title("Server update")
            .child(
                div()
                    .text_size(px(UI_TEXT))
                    .whitespace_normal()
                    .child(self.daemon_update.detail()),
            )
            .on_open_change(move |open, _, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.daemon_update.details = open;
                    cx.notify();
                });
            })
            .into_any_element()
    }

    pub(super) fn update_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let status = self
            .daemon_update
            .status()
            .unwrap_or("Server update details");
        Button::new("server-update-status")
            .ghost()
            .label(status)
            .accessibility_label(format!("{status}. Show server update details"))
            .tooltip("Server update")
            .on_click(cx.listener(|view, _, _, cx| {
                view.daemon_update.show_details();
                cx.notify();
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn compatible_updates_ignore_busy_agents_and_do_not_infer_completion() {
        let mut state = super::super::test_support::state(vec![], vec![]);
        state.build_id = Some("old".into());
        state.server_busy_agents = Some(24);
        state.update = Some(daemon::ServerUpdate {
            capabilities: vec!["pty-host-handoff-v1".into()],
            phase: "ready".into(),
            compatible: true,
            ..Default::default()
        });
        let mut notice = Notice {
            enabled: true,
            ..Default::default()
        };
        assert!(notice.observe(&state));
        assert_eq!(notice.action().0, "Update server");
        assert_eq!(notice.message(), "Update the server; agents keep running");
        assert!(!notice.action().1.contains("pause"));
        for phase in ["blocked", "waiting_checks", "failed"] {
            let update = state.update.as_mut().unwrap();
            update.phase = phase.into();
            update.compatible = false;
            update.blockers = vec!["another project has an active check".into()];
            assert!(!notice.observe(&state));
            assert!(
                notice
                    .detail()
                    .contains("another project has an active check")
            );
        }
        state.build_id = Some(crate::build_id::BUILD_ID.into());
        let update = state.update.as_mut().unwrap();
        update.phase = "attaching".into();
        update.handoff_id = Some("same-id".into());
        assert!(
            notice.observe(&state),
            "a matching replacement build still needs acknowledgement"
        );
        assert!(notice.visible());
        assert_eq!(notice.status(), Some("Reattaching terminals…"));
        state.update.as_mut().unwrap().phase = "complete".into();
        assert!(!notice.observe(&state));
        assert!(!notice.visible());
        assert_eq!(notice.status(), None);
    }

    #[gpui_kit::test]
    fn native_update_details_are_keyboard_dismissible_and_actions_fit_compact_windows(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::base::Root;
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        for width in [1440., 700.] {
            let actions = Rc::new(Cell::new(0));
            let observed = actions.clone();
            let window = cx.open_window(size(px(width), px(700.)), move |window, cx| {
                let project = cx.new(|cx| {
                    Project::new(
                        Endpoint::parse("http://127.0.0.1:1").unwrap(),
                        None,
                        None,
                        window,
                        cx,
                    )
                });
                project.update(cx, |project, cx| {
                    let mut state = super::super::test_support::state(vec![], vec![]);
                    state.build_id = Some("previous-build".into());
                    state.server_busy_agents = Some(24);
                    state.update = Some(daemon::ServerUpdate {
                        capabilities: vec!["pty-host-handoff-v1".into()],
                        phase: "ready".into(),
                        compatible: true,
                        hosts: 2,
                        attached_hosts: 2,
                        live_terminals: 24,
                        ..Default::default()
                    });
                    project.daemon_update.enabled = true;
                    project.daemon_update.observe(&state);
                    project.state = Some(state);
                    cx.notify();
                });
                cx.subscribe(&project, move |_, _, event, _| {
                    if matches!(event, ProjectEvent::RestartUpdated) {
                        observed.set(observed.get() + 1);
                    }
                })
                .detach();
                Root::new(project, window, cx)
            });
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.activate_window();
                window.render_frame(cx);
                let action = window.find("restart-updated-daemon");
                assert_eq!(
                    action.label(),
                    Some("Update the machine server and keep compatible agents running")
                );
                assert!(action.bounds().right() <= px(width));
                window.click("server-update-details", cx);
                window.render_frame(cx);
                assert_eq!(window.find_all_by_role(Role::Dialog).len(), 1);
                window.press("escape", cx);
                window.render_frame(cx);
                assert!(window.find_all_by_role(Role::Dialog).is_empty());
                window.click("restart-updated-daemon", cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(actions.get(), 1);
            cx.update_window(window.into(), |_, window, _| window.remove_window())
                .unwrap();
        }
    }

    #[test]
    fn unknown_handoffs_offer_only_explicit_restart_and_later() {
        for capabilities in [vec![], vec!["future-handoff".into()]] {
            let mut state = super::super::test_support::state(vec![], vec![]);
            state.build_id = Some("different-build".into());
            state.update = Some(daemon::ServerUpdate {
                capabilities,
                phase: "ready".into(),
                compatible: true,
                ..Default::default()
            });
            let mut notice = Notice {
                enabled: true,
                ..Default::default()
            };
            for busy_agents in [0, 24] {
                state.server_busy_agents = Some(busy_agents);
                assert!(
                    !notice.observe(&state),
                    "unknown handoffs never auto-restart"
                );
                assert!(notice.visible() && notice.can_update());
                assert_eq!(notice.action().0, "Restart now");
                assert!(notice.action().1.contains("pause"));
                assert!(
                    notice
                        .message()
                        .contains(&format!("pauses {busy_agents} agents"))
                );
                assert!(notice.detail().contains("interrupting restart"));
            }
            notice.attached(Update::Later);
            assert!(!notice.visible() && !notice.observe(&state));
            let mut next_launch = Notice {
                enabled: true,
                ..Default::default()
            };
            assert!(!next_launch.observe(&state));
            assert!(next_launch.visible());
            state.build_id = Some(crate::build_id::BUILD_ID.into());
            assert!(!next_launch.observe(&state) && !next_launch.visible());
            next_launch.attached(Update::Restarted);
            assert_eq!(next_launch.status(), Some(RESTARTED));
        }
    }

    #[test]
    fn only_a_pending_handoff_or_restart_marks_an_update_in_progress() {
        for phase in [
            "ready",
            "blocked",
            "waiting_checks",
            "prepared",
            "detaching",
            "attaching",
            "failed",
            "complete",
        ] {
            for handoff in [false, true] {
                let update = daemon::ServerUpdate {
                    capabilities: vec!["pty-host-handoff-v1".into()],
                    phase: phase.into(),
                    handoff_id: handoff.then(|| "test-handoff".into()),
                    compatible: true,
                    ..Default::default()
                };
                let pending = update.pending() && phase != "failed";
                let mut notice = Notice {
                    observation: Some(update),
                    ..Default::default()
                };
                assert_eq!(notice.updating(), pending, "{phase}, handoff={handoff}");
                if pending {
                    assert!(!notice.can_update());
                    assert!(notice.status().is_some());
                }
                notice.restarting = true;
                assert_eq!(notice.updating(), phase != "failed");
            }
        }
        let mut restart = Notice {
            restarting: true,
            ..Default::default()
        };
        assert!(restart.updating());
        assert_eq!(restart.status(), Some("Restarting machine server…"));
        assert!(!restart.can_update());
        restart.attached(Update::Restarted);
        assert!(!restart.updating());
        assert_eq!(restart.status(), Some(RESTARTED));
    }

    #[gpui_kit::test]
    fn pending_updates_agree_across_title_popup_banner_and_status_bar(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{
            base::Root,
            test::{TestQueryExt as _, TestWindowExt as _},
        };
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(1000.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                Project::new(
                    Endpoint::parse("http://127.0.0.1:1").unwrap(),
                    None,
                    None,
                    window,
                    cx,
                )
            });
            project = Some(view.clone());
            Root::new(view, window, cx)
        });
        let project = project.unwrap();
        cx.run_until_parked();
        for (phase, status) in [
            ("waiting_checks", "Waiting for checks…"),
            ("prepared", "Preparing server update…"),
            ("detaching", "Updating server…"),
            ("attaching", "Reattaching terminals…"),
        ] {
            cx.update_entity(&project, |project, cx| {
                let mut state = super::super::test_support::state(vec![], vec![]);
                state.build_id = Some("previous-build".into());
                state.update = Some(daemon::ServerUpdate {
                    capabilities: vec!["pty-host-handoff-v1".into()],
                    phase: phase.into(),
                    handoff_id: Some("busy-mark-test".into()),
                    ..Default::default()
                });
                assert!(state.update.as_ref().unwrap().pending());
                project.connection = if phase == "detaching" {
                    crate::workbench::Connection::Reconnecting
                } else {
                    crate::workbench::Connection::Connected
                };
                project.daemon_update.enabled = true;
                project.daemon_update.observe(&state);
                project.daemon_update.server_popup_open = false;
                project.state = Some(state);
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.activate_window();
                window.render_frame(cx);
                assert_eq!(
                    window.find("title-connection").label(),
                    Some("Updating server…"),
                    "{phase}"
                );
                assert_eq!(
                    window.find("title-server-loading").role(),
                    Some(Role::Status)
                );
                assert_ne!(window.find("title-connection").disabled(), Some(true));
                assert_eq!(
                    window.find("restart-updated-daemon").disabled(),
                    Some(true),
                    "{phase}"
                );
                assert_eq!(
                    window.find("server-update-status").label(),
                    Some(format!("{status}. Show server update details").as_str())
                );
                window.click("title-connection", cx);
                window.render_frame(cx);
                assert_eq!(
                    window.find("server-update-phase").label(),
                    Some(status),
                    "{phase}"
                );
                assert!(window.try_find("popup-start-server").is_none());
                window.click("popup-server-update-details", cx);
                window.render_frame(cx);
                assert_eq!(window.find_all_by_role(Role::Dialog).len(), 1);
                assert!(window.try_find("server-details-popup").is_none());
                window.press("escape", cx);
            })
            .unwrap();
        }

        cx.update_entity(&project, |project, cx| {
            project.daemon_update.observation = None;
            project.daemon_update.restarting = true;
            project.connection = crate::workbench::Connection::Reconnecting;
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("title-connection").label(),
                Some("Updating server…")
            );
            window.click("title-connection", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("server-update-phase").label(),
                Some("Restarting machine server…")
            );
            window.press("escape", cx);
        })
        .unwrap();

        for phase in ["failed", "complete"] {
            cx.update_entity(&project, |project, cx| {
                let mut state = super::super::test_support::state(vec![], vec![]);
                state.build_id = Some(crate::build_id::BUILD_ID.into());
                state.update = Some(daemon::ServerUpdate {
                    capabilities: vec!["pty-host-handoff-v1".into()],
                    phase: phase.into(),
                    handoff_id: Some("busy-mark-test".into()),
                    ..Default::default()
                });
                project.daemon_update.restarting = false;
                project.daemon_update.observe(&state);
                project.connection = crate::workbench::Connection::Connected;
                project.state = Some(state);
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("title-connection").label(), Some("Connected"));
                assert!(window.try_find("title-server-loading").is_none());
                window.click("title-connection", cx);
                window.render_frame(cx);
                assert!(window.try_find("server-details-popup").is_none());
                if phase == "failed" {
                    assert_ne!(window.find("restart-updated-daemon").disabled(), Some(true));
                    assert_eq!(
                        window.find("server-update-status").label(),
                        Some("Server update needs attention. Show server update details")
                    );
                    window.click("server-update-details", cx);
                    window.render_frame(cx);
                    assert_eq!(window.find_all_by_role(Role::Dialog).len(), 1);
                    window.press("escape", cx);
                } else {
                    assert!(window.try_find("restart-updated-daemon").is_none());
                    assert!(window.try_find("server-update-status").is_none());
                }
            })
            .unwrap();
        }
    }
}
