use super::{CloseScope, Endpoint, Project};
use crate::daemon::{ShellInfo, TaskInfo};
use gpui_cn::{Button, ReduceMotion, Theme};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, Window, WindowHandle, base::Root, div, px, size,
    test::TestWindowExt as _,
};
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct Spy {
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Spy {
    fn start() -> (Endpoint, Self) {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (log, done) = (requests.clone(), stop.clone());
        let worker = thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                let (mut socket, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut chunk = [0; 1024];
                    let n = socket.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.split_once(':')
                                    .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                                    .map(|(_, value)| value.trim().parse().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&bytes)
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned();
                log.lock().unwrap().push(request.clone());
                let path = request.split_whitespace().nth(1).unwrap();
                let body = if request.starts_with("DELETE ") {
                    "{}".into()
                } else {
                    let id = path.split('/').nth(3).unwrap();
                    serde_json::json!({"id":id,"status":"exited","has_terminal":false,"exit_code":0,"agent":"codex","workspace":if id == "root" { None } else { Some("root") },"shells":[]}).to_string()
                };
                write!(
                    socket,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (
            endpoint,
            Self {
                requests,
                stop,
                worker: Some(worker),
            },
        )
    }
    fn routes(&self) -> Vec<String> {
        let mut routes: Vec<_> = self
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                request
                    .split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        routes.sort();
        routes
    }
}
impl Drop for Spy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let joined = self.worker.take().unwrap().join();
        if !thread::panicking() {
            joined.unwrap();
        }
    }
}

fn shell(number: u8) -> ShellInfo {
    ShellInfo {
        id: format!("root.{number}"),
        task: "root".into(),
        title: format!("Shell {number}"),
        cwd: "/fixture".into(),
        ..Default::default()
    }
}

struct Harness(Entity<Project>);
impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |view, cx| {
            div()
                .size_full()
                .track_focus(&view.tab_focus)
                .child(
                    div().h(px(32.)).w(px(112.)).child(
                        view.bulk_close_confirmation(
                            "root.1",
                            Button::new("bulk-test-anchor")
                                .label("Tabs")
                                .into_any_element(),
                            cx,
                        ),
                    ),
                )
                .child(
                    Button::new("bulk-test-outside")
                        .label("Outside")
                        .absolute()
                        .left(px(600.))
                        .top(px(600.)),
                )
        })
    }
}

struct Setup {
    window: WindowHandle<Root>,
    view: Entity<Project>,
    spy: Spy,
}
fn setup(cx: &mut TestAppContext, active: usize, inactive: bool) -> Setup {
    cx.background_executor.allow_parking();
    let (endpoint, spy) = Spy::start();
    let mut project = None;
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        Theme::update(cx, |theme| theme.reduce_motion = ReduceMotion::On);
        crate::workbench::init(Endpoint::unix("/tmp/treadle-disconnected-9.sock"), cx);
    });
    let window = cx.open_window(size(px(800.), px(700.)), |window, cx| {
        let view = cx.new(|cx| {
            Project::new(
                Endpoint::unix("/tmp/treadle-disconnected-9.sock"),
                None,
                None,
                window,
                cx,
            )
        });
        view.update(cx, |view, cx| {
            let mut state = crate::ui::test_support::state(vec![], vec![]);
            state.root.shells = vec![shell(1), shell(2)];
            if active > 0 {
                state.root.agent = Some("codex".into());
                state.root.profile = Some("codex".into());
                state.root.status = "working".into();
                state.root.has_terminal = true;
            }
            for index in 1..active {
                let label = match index {
                    1 => "claude".into(),
                    2 => "smith".into(),
                    _ => format!("agent-{index}"),
                };
                state.tasks.push(TaskInfo {
                    id: format!("agent-{index}"),
                    workspace: Some("root".into()),
                    agent: Some("claude".into()),
                    profile: Some(label),
                    status: "waiting".into(),
                    has_terminal: true,
                    ..Default::default()
                });
            }
            if inactive {
                state.tasks.push(TaskInfo {
                    id: "finished".into(),
                    workspace: Some("root".into()),
                    agent: Some("codex".into()),
                    status: "hibernated".into(),
                    paused: true,
                    ..Default::default()
                });
            }
            let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
            tabs.sync_agents(&crate::workspaces::agents(&state, "root"));
            for tab in &tabs.tabs {
                view.panes.show(crate::panes::Tab {
                    workspace: "root".into(),
                    id: tab.id.clone(),
                });
            }
            view.panes.show(crate::panes::Tab {
                workspace: "root".into(),
                id: "root.1".into(),
            });
            view.tabs.insert("root".into(), tabs);
            view.state = Some(state);
            view.endpoint = endpoint;
            view.managed = true;
            view.presented = false;
            view.pane_area = size(px(800.), px(600.));
            view.pane_minimum = size(px(180.), px(138.));
            view.close_pane_tabs("root.1", CloseScope::All, window, cx);
        });
        project = Some(view.clone());
        let host = cx.new(|cx| {
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            Harness(view)
        });
        Root::new(host, window, cx)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.activate_window();
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    Setup {
        window,
        view: project.unwrap(),
        spy,
    }
}

fn wait_for_requests(setup: &Setup, cx: &mut TestAppContext, count: usize) {
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if setup.spy.routes().len() == count
            && cx.read(|cx| setup.view.read(cx).bulk_close.is_none())
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "requests: {:?}",
            setup.spy.routes()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn cancel_button_closes_nothing_and_restores_terminal_focus(cx: &mut TestAppContext) {
    let setup = setup(cx, 2, true);
    setup.view.update(cx, |view, _| {
        view.managed = false;
    });
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.click("bulk-close-cancel", cx);
        window.render_frame(cx);
        assert!(window.try_find("bulk-close-stop").is_none());
        assert_eq!(
            window.focused(cx),
            Some(setup.view.read(cx).tab_focus.clone())
        );
    })
    .unwrap();
    assert!(setup.spy.routes().is_empty());
    cx.read(|cx| assert!(setup.view.read(cx).bulk_close.is_none()));
}

#[gpui_kit::test]
fn keep_agents_button_closes_only_shells_and_inactive_agents(cx: &mut TestAppContext) {
    let setup = setup(cx, 2, true);
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.click("bulk-close-keep", cx)
    })
    .unwrap();
    wait_for_requests(&setup, cx, 3);
    assert_eq!(
        setup.spy.routes(),
        [
            "DELETE /api/shells/root.1",
            "DELETE /api/shells/root.2",
            "POST /api/tasks/finished/close-inactive"
        ]
    );
}

#[gpui_kit::test]
fn stop_and_close_button_uses_normal_stop_for_active_agents(cx: &mut TestAppContext) {
    let setup = setup(cx, 2, true);
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.click("bulk-close-stop", cx)
    })
    .unwrap();
    wait_for_requests(&setup, cx, 5);
    assert_eq!(
        setup.spy.routes(),
        [
            "DELETE /api/shells/root.1",
            "DELETE /api/shells/root.2",
            "POST /api/tasks/agent-1/kill",
            "POST /api/tasks/finished/close-inactive",
            "POST /api/tasks/root/kill"
        ]
    );
}

#[gpui_kit::test]
fn no_active_agents_close_immediately_without_a_popover(cx: &mut TestAppContext) {
    let setup = setup(cx, 0, true);
    cx.update_window(setup.window.into(), |_, window, _| {
        assert!(window.try_find("bulk-close-cancel").is_none())
    })
    .unwrap();
    wait_for_requests(&setup, cx, 3);
    assert_eq!(
        setup.spy.routes(),
        [
            "DELETE /api/shells/root.1",
            "DELETE /api/shells/root.2",
            "POST /api/tasks/finished/close-inactive"
        ]
    );
}

#[gpui_kit::test]
fn escape_and_outside_click_cancel_without_requests(cx: &mut TestAppContext) {
    let setup = setup(cx, 2, true);
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.press("escape", cx)
    })
    .unwrap();
    cx.read(|cx| assert!(setup.view.read(cx).bulk_close.is_none()));
    setup.view.update(cx, |view, _| {
        view.bulk_close = Some(super::BulkCloseWarning {
            anchor: "root.1".into(),
            targets: vec![],
            message: "Confirm close".into(),
        })
    });
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        window.click("bulk-test-outside", cx);
    })
    .unwrap();
    cx.read(|cx| assert!(setup.view.read(cx).bulk_close.is_none()));
    assert!(setup.spy.routes().is_empty());
}

#[gpui_kit::test]
fn confirmation_names_three_agents_then_counts_the_rest(cx: &mut TestAppContext) {
    let setup = setup(cx, 5, false);
    cx.read(|cx| {
        let message = &setup.view.read(cx).bulk_close.as_ref().unwrap().message;
        assert!(message.starts_with("Close 7 tabs? 5 agents are still working:"));
        for label in [
            "codex · Default",
            "claude · Default",
            "smith · Default",
            "+2 more",
        ] {
            assert!(message.contains(label), "{message}");
        }
        assert!(!message.contains("agent-3"));
    });
}
