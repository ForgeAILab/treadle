use super::*;
use core::prelude::v1::test;
use gpui_cn::terminal::{FixtureSource, TerminalConfig, TerminalState};
use gpui_kit::base::Root;
use gpui_kit::{Render, TestAppContext, WindowHandle, test::TestWindowExt as _};
use std::{
    cell::RefCell,
    io::{Read, Write},
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

struct Host(Entity<Project>);
impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |view, cx| {
            let pane = view.panes.pane(view.panes.focused).unwrap().clone();
            view.terminal_pane(&pane, size(px(640.), px(300.)), cx)
        })
    }
}

fn fixture(cx: &mut TestAppContext, endpoint: Endpoint) -> (WindowHandle<Root>, Entity<Project>) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
    });
    let slot = Rc::new(RefCell::new(None));
    let result = slot.clone();
    let window = cx.open_window(size(px(640.), px(340.)), move |window, cx| {
        let project = cx.new(|cx| {
            let mut view = Project::new(endpoint, None, None, window, cx);
            view.state = Some(super::super::test_support::state(vec![], vec![]));
            let shell = daemon::ShellInfo {
                id: "root.1".into(),
                task: "root".into(),
                title: "Old shell".into(),
                cwd: "/fixture".into(),
                ..Default::default()
            };
            let tabs = view.tabs.entry("root".into()).or_default();
            tabs.add_shell(&shell);
            tabs.mark_exited("root.1");
            view.panes.show(crate::panes::Tab {
                workspace: "root".into(),
                id: "root.1".into(),
            });
            let (source, input) =
                crate::terminal_input::with_input(FixtureSource::new("saved shell output"));
            let terminal =
                cx.new(|cx| TerminalState::new(source, TerminalConfig::default(), window, cx));
            cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
            let session = Session::new(
                terminal,
                daemon::TerminalStream {
                    resize: std::sync::mpsc::channel().0,
                    output: Arc::new(AtomicBool::new(true)),
                    live_output: Arc::new(AtomicBool::new(false)),
                },
                false,
                input,
                cx,
                |_, _| {},
            );
            view.terminals.insert("root.1".into(), session);
            view.pane_area = size(px(640.), px(332.));
            view.refresh(window, cx);
            view
        });
        slot.replace(Some(project.clone()));
        let host = cx.new(|cx| {
            cx.observe(&project, |_, _, cx| cx.notify()).detach();
            Host(project)
        });
        Root::new(host, window, cx)
    });
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    let project = result.borrow_mut().take().unwrap();
    (window, project)
}

#[gpui_kit::test]
fn ended_shell_banner_has_working_close_and_reopen_controls(cx: &mut TestAppContext) {
    let (window, project) = fixture(cx, Endpoint::parse("http://127.0.0.1:9").unwrap());
    cx.update_window(window.into(), |_, window, cx| {
        assert_eq!(window.find("shell-status-1").label(), Some("Shell ended"));
        assert_eq!(window.find("reopen-shell-view").label(), Some("Reopen"));
        window.click("close-shell-view", cx);
    })
    .unwrap();
    cx.run_until_parked();
    project.read_with(cx, |view, _| {
        assert!(view.tabs["root"].get("root.1").is_none());
        assert_eq!(
            view.panes.active().map(|tab| tab.id.as_str()),
            Some(crate::workspace_tabs::WorkspaceTabs::OVERVIEW)
        );
    });
}

fn response(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[gpui_kit::test]
fn reopening_replaces_the_ended_tab_in_the_same_pane(cx: &mut TestAppContext) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = Endpoint::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let server = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream
                .set_read_timeout(Some(crate::test_wait::LIMIT))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 2048];
            let end = loop {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let header = String::from_utf8_lossy(&request[..end]).into_owned();
            let length = header
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|n| n.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while request.len() < end + length {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            if header.starts_with("POST /api/tasks/root/shells ") {
                response(
                    &mut stream,
                    "200 OK",
                    r#"{"id":"root.2","task":"root","title":"New shell","cwd":"/fixture"}"#,
                );
                return;
            }
            response(
                &mut stream,
                "503 Service Unavailable",
                r#"{"error":"fixture poll unavailable"}"#,
            );
        }
    });
    let (window, project) = fixture(cx, endpoint);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("reopen-shell-view", cx)
    })
    .unwrap();
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if project.read_with(cx, |view, _| view.tabs["root"].get("root.2").is_some()) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "shell creation response"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    project.read_with(cx, |view, _| {
        assert!(view.tabs["root"].get("root.1").is_none());
        assert_eq!(view.panes.focused, 1);
        assert_eq!(view.panes.panes().len(), 1);
        assert_eq!(view.panes.active().unwrap().id, "root.2");
    });
    server.join().unwrap();
}

/// A pane whose agent tab has no session yet, over `state`.
fn unattached(
    cx: &mut TestAppContext,
    state: Option<State>,
) -> (WindowHandle<Root>, Entity<Project>) {
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::unix("/tmp/treadle-pane-loading.sock");
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
    });
    let slot = Rc::new(RefCell::new(None));
    let result = slot.clone();
    let window = cx.open_window(size(px(640.), px(340.)), move |window, cx| {
        let project = cx.new(|cx| {
            let mut view = Project::new(endpoint, None, None, window, cx);
            let mut task = super::super::test_support::task("t1", "app");
            task.has_terminal = true;
            task.status = "working".into();
            let agents = super::super::test_support::state(vec![], vec![task]);
            view.tabs
                .entry("t1".into())
                .or_default()
                .sync_agents(&crate::workspaces::agents(&agents, "t1"));
            view.state = state;
            view.selected = "t1".into();
            view.panes.show(crate::panes::Tab {
                workspace: "t1".into(),
                id: "t1".into(),
            });
            view.pane_area = size(px(640.), px(332.));
            view
        });
        slot.replace(Some(project.clone()));
        let host = cx.new(|cx| {
            cx.observe(&project, |_, _, cx| cx.notify()).detach();
            Host(project)
        });
        Root::new(host, window, cx)
    });
    let project = result.borrow_mut().take().unwrap();
    (window, project)
}

fn agent_state() -> State {
    let mut task = super::super::test_support::task("t1", "app");
    task.has_terminal = true;
    task.status = "working".into();
    super::super::test_support::state(vec![], vec![task])
}

/// The pane's spinner, when shown, and its New shell, with whether it is
/// disabled.
fn pane_shows(cx: &mut TestAppContext, window: WindowHandle<Root>) -> (bool, Option<bool>) {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("terminal-t1").is_none(), "no session");
        let spinner = window.try_find("pane-loading").inspect(|spinner| {
            assert_eq!(spinner.role(), Some(Role::Status));
            assert_eq!(spinner.label(), Some("Loading"));
            assert_eq!(spinner.bounds().size, size(px(ICON_LG), px(ICON_LG)));
        });
        let new_shell = window
            .try_find("empty-new-shell")
            .map(|button| button.disabled().unwrap_or(false));
        (spinner.is_some(), new_shell)
    })
    .unwrap()
}

#[gpui_kit::test]
fn before_state_the_pane_shows_only_the_spinner_or_nothing(cx: &mut TestAppContext) {
    let (window, project) = unattached(cx, None);
    let set = |cx: &mut TestAppContext, connection, server: Option<daemon::ServerStatus>| {
        project.update(cx, |view, cx| {
            view.connection = connection;
            view.daemon_update.server = server;
            cx.notify();
        });
    };
    let starting = daemon::ServerStatus {
        connection: daemon::ServerConnection::Stopped,
        stop: Some(Default::default()),
        as_of_ms: None,
        starting: true,
        start_failed: None,
        restarted: None,
    };
    for (connection, server) in [
        (crate::workbench::Connection::Connected, None),
        (crate::workbench::Connection::Reconnecting, None),
        (
            crate::workbench::Connection::Stopped,
            Some(starting.clone()),
        ),
    ] {
        set(cx, connection, server);
        assert_eq!(pane_shows(cx, window), (true, None), "{connection:?}");
    }
    let mut failed = starting;
    failed.starting = false;
    failed.start_failed = Some("address in use".into());
    for server in [None, Some(failed)] {
        set(cx, crate::workbench::Connection::Stopped, server);
        assert_eq!(pane_shows(cx, window), (false, None), "an empty pane");
    }
}

#[gpui_kit::test]
fn a_loaded_board_keeps_new_shell_beside_the_spinner(cx: &mut TestAppContext) {
    let (window, project) = unattached(cx, Some(agent_state()));
    let (spinner, new_shell) = pane_shows(cx, window);
    assert!(spinner);
    assert_eq!(new_shell, Some(false));
    cx.update_window(window.into(), |_, window, _| {
        let spinner = window.find("pane-loading").bounds();
        let button = window.find("empty-new-shell").bounds();
        assert!(
            spinner.bottom() <= button.top(),
            "the spinner sits above New shell"
        );
        assert_eq!(spinner.center().x, button.center().x);
    })
    .unwrap();
    project.update(cx, |view, cx| {
        view.pending_shells.insert("t1".into());
        cx.notify();
    });
    assert_eq!(
        pane_shows(cx, window),
        (true, Some(true)),
        "a pending shell"
    );
    project.update(cx, |view, cx| {
        view.pending_shells.clear();
        view.connection = crate::workbench::Connection::Stopped;
        cx.notify();
    });
    assert_eq!(
        pane_shows(cx, window),
        (false, Some(false)),
        "a stopped server is not loading"
    );
}
