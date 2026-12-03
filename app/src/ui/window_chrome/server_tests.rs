use super::*;
use core::prelude::v1::test;
use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt as _};

fn stopped() -> daemon::ServerStatus {
    daemon::ServerStatus {
        connection: daemon::ServerConnection::Stopped,
        stop: Some(daemon::ServerStop {
            at_ms: Some(1_793_996_820_000),
            reason: Some("app quit".into()),
        }),
        as_of_ms: None,
        starting: false,
        start_failed: None,
        restarted: None,
    }
}

#[test]
fn popup_details_keep_verified_stop_facts_during_start_and_failure() {
    let mut server = stopped();
    let zone = chrono::FixedOffset::east_opt(0).unwrap();
    let expected = "Stopped 20:27 · app quit";
    assert_eq!(
        server_details(Connection::Stopped, Some(&server), None, &zone),
        expected
    );
    server.starting = true;
    assert_eq!(
        server_details(Connection::Stopped, Some(&server), None, &zone),
        expected
    );
    server.starting = false;
    server.start_failed = Some("bind: Address already in use".into());
    assert_eq!(
        server_details(Connection::Stopped, Some(&server), None, &zone),
        expected
    );
    server.stop = None;
    assert_eq!(
        server_details(Connection::Stopped, Some(&server), None, &zone),
        "Stopped"
    );
    assert_eq!(
        server_details(
            Connection::Reconnecting,
            None,
            Some("/api/state: timed out"),
            &zone
        ),
        "Reconnecting… timed out"
    );
}

struct Host {
    connection: Connection,
    error: Option<String>,
    server: daemon::ServerStatus,
    open: bool,
    tooltips: Rc<RefCell<IconTooltips>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut notice = daemon_update::Notice::default();
        notice.server = Some(self.server.clone());
        notice.server_popup_open = self.open;
        div().size_full().child(title_bar_with_server(
            "Fixture",
            self.connection,
            &notice,
            self.error.as_deref(),
            "unix:///tmp/title-server-popup-test.sock#one".into(),
            {
                let owner = cx.weak_entity();
                move |open, _, cx| {
                    let _ = owner.update(cx, |host, cx| {
                        host.open = open;
                        cx.notify();
                    });
                }
            },
            |_, _| {},
            &self.tooltips,
        ))
    }
}

fn host(cx: &mut TestAppContext, connection: Connection) -> (WindowHandle<Root>, Entity<Host>) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
    });
    let mut host = None;
    let window = cx.open_window(size(px(1000.), px(600.)), |window, cx| {
        let view = cx.new(|_| Host {
            connection,
            error: None,
            server: stopped(),
            open: false,
            tooltips: Rc::default(),
        });
        host = Some(view.clone());
        Root::new(view, window, cx)
    });
    cx.update_window(window.into(), |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    (window, host.unwrap())
}

#[gpui_kit::test]
fn board_write_error_uses_the_inline_mark_and_hover_until_the_server_clears_it(
    cx: &mut TestAppContext,
) {
    let (window, host) = host(cx, Connection::Connected);
    let message = "Failed to save state.json: injected write failure";
    cx.update_entity(&host, |host, cx| {
        host.error = Some(message.into());
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let mark = window.find("board-write-error");
        assert_eq!(mark.label(), Some(format!("Error: {message}").as_str()));
        assert_eq!(mark.bounds().size.width, px(ICON));
        window.hover("board-write-error", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(700));
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("kit-tooltip").label(), Some(message));
    })
    .unwrap();
    cx.update_entity(&host, |host, cx| {
        host.error = None;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("board-write-error").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn popup_starts_through_the_shared_action_blocks_duplicates_and_shows_failure_on_hover(
    cx: &mut TestAppContext,
) {
    let (window, host) = host(cx, Connection::Stopped);
    let actions = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let actions = actions.clone();
        let host = host.downgrade();
        App::on_action(cx, move |action: &crate::workbench::ManageProject, cx| {
            actions.borrow_mut().push(action.clone());
            let _ = host.update(cx, |host, cx| {
                host.server.starting = true;
                cx.notify();
            });
        });
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("server-details-popup").is_none());
        assert_eq!(
            window.find("title-connection").label(),
            Some("Server stopped")
        );
        window.click("title-connection", cx);
        window.render_frame(cx);
        assert!(
            window
                .find("server-stop-details")
                .label()
                .unwrap()
                .ends_with(" · app quit")
        );
        window.click("popup-start-server", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        actions.borrow().len(),
        1,
        "the pointer click must dispatch Start server"
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("popup-start-server").label(),
            Some("Starting the machine server")
        );
        window.click("popup-start-server", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        &*actions.borrow(),
        &[crate::workbench::ManageProject {
            endpoint: "unix:///tmp/title-server-popup-test.sock#one".into(),
            operation: "start".into(),
        }]
    );

    cx.update_entity(&host, |host, cx| {
        host.server.starting = false;
        host.server.start_failed = Some("bind: Address already in use".into());
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(window.find("popup-start-server").disabled(), Some(true));
        let error = window.find("popup-server-start-error");
        assert_eq!(error.label(), Some("Error: bind: Address already in use"));
        assert_eq!(error.bounds().size.width, px(ICON));
        assert!(error.bounds().left() >= window.find("popup-start-server").bounds().right());
        assert!(
            window
                .try_find("kit-tooltip")
                .is_none_or(|tip| !tip.visible())
        );
        window.hover("popup-server-start-error", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(700));
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("kit-tooltip").label(),
            Some("bind: Address already in use")
        );
        window.click("popup-start-server", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(actions.borrow().len(), 2, "a failed start can be retried");
    cx.update_entity(&host, |host, cx| {
        host.connection = Connection::Connected;
        host.server.starting = false;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("server-details-popup").is_none());
        window.click("title-connection", cx);
        window.render_frame(cx);
        assert!(window.try_find("server-details-popup").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn reconnecting_popup_opens_from_the_keyboard_and_escape_dismisses_it(cx: &mut TestAppContext) {
    let (window, _) = host(cx, Connection::Reconnecting);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("title-connection").label(),
            Some("Reconnecting…")
        );
        window.focus_next(cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("server-stop-details").label(),
            Some("Reconnecting…")
        );
        assert_ne!(window.find("popup-start-server").disabled(), Some(true));
        window.press("escape", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("server-details-popup").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn manual_and_automatic_starts_replace_the_warning_and_keep_the_popup_available(
    cx: &mut TestAppContext,
) {
    for automatic in [false, true] {
        let endpoint = Endpoint::unix(format!("/tmp/title-busy-start-{automatic}.sock"));
        daemon::set_test_server_state(
            &endpoint,
            Some((
                daemon::ServerConnection::Stopped,
                daemon::ServerStop::default(),
            )),
        );
        assert!(daemon::begin_server_start(&endpoint));
        let (window, host) = host(cx, Connection::Stopped);
        cx.update_entity(&host, |host, cx| {
            host.server = daemon::server_status(&endpoint).unwrap();
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("title-connection").label(),
                Some("Starting server…")
            );
            assert_eq!(
                window.find("title-server-loading").role(),
                Some(Role::Status)
            );
            assert_ne!(window.find("title-connection").disabled(), Some(true));
            window.click("title-connection", cx);
            window.render_frame(cx);
            assert_eq!(window.find("popup-start-server").disabled(), Some(true));
            assert_eq!(window.find("server-stop-details").label(), Some("Stopped"));
        })
        .unwrap();
        daemon::finish_server_start(&endpoint, Ok(()), automatic);
        daemon::set_test_server_state(
            &endpoint,
            Some((
                daemon::ServerConnection::Connected,
                daemon::ServerStop::default(),
            )),
        );
        cx.update_entity(&host, |host, cx| {
            host.connection = Connection::Connected;
            host.server = daemon::server_status(&endpoint).unwrap();
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("title-connection").label(), Some("Connected"));
            assert!(window.try_find("server-details-popup").is_none());
            window.remove_window();
        })
        .unwrap();
        daemon::set_test_server_state(&endpoint, None);
    }
}
