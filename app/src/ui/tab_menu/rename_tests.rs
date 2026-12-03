use super::{Endpoint, Project};
use crate::daemon::ShellInfo;
use gpui_cn::{ReduceMotion, Theme};
use gpui_kit::prelude::FluentBuilder as _;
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

struct Server {
    requests: Arc<Mutex<Vec<serde_json::Value>>>,
    release: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start() -> (Endpoint, Self) {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let release = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (log, ready, done) = (requests.clone(), release.clone(), stop.clone());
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
                let mut data = Vec::new();
                let body = loop {
                    let mut bytes = [0; 1024];
                    let n = socket.read(&mut bytes).unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&bytes[..n]);
                    if let Some(end) = data.windows(4).position(|part| part == b"\r\n\r\n") {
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
                            assert!(headers.starts_with("PATCH /api/shells/root.1 "));
                            break serde_json::from_slice::<serde_json::Value>(
                                &data[end + 4..end + 4 + length],
                            )
                            .unwrap();
                        }
                    }
                };
                log.lock().unwrap().push(body.clone());
                while !ready.load(Ordering::Acquire) && !done.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(2));
                }
                if done.load(Ordering::Acquire) {
                    return;
                }
                let response = serde_json::json!({"id":"root.1","task":"root","title":body["title"],"cwd":"/fixture"}).to_string();
                write!(
                    socket,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
            }
        });
        (
            endpoint,
            Self {
                requests,
                release,
                stop,
                worker: Some(worker),
            },
        )
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

struct Harness(Entity<Project>);
impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |view, cx| {
            div()
                .size_full()
                .track_focus(&view.tab_focus)
                .when(view.rename_shell.is_some(), |body| {
                    body.child(view.rename_shell_dialog(cx))
                })
        })
    }
}
struct Setup {
    window: WindowHandle<Root>,
    view: Entity<Project>,
    server: Server,
}
fn setup(cx: &mut TestAppContext) -> Setup {
    cx.background_executor.allow_parking();
    let (endpoint, server) = Server::start();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        Theme::update(cx, |theme| theme.reduce_motion = ReduceMotion::On);
        crate::workbench::init(Endpoint::unix("/tmp/treadle-disconnected-9.sock"), cx);
    });
    let mut project = None;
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
            view.endpoint = endpoint;
            let shell = ShellInfo {
                id: "root.1".into(),
                task: "root".into(),
                title: "Shell 1".into(),
                cwd: "/fixture".into(),
                ..Default::default()
            };
            let mut state = crate::ui::test_support::state(vec![], vec![]);
            state.root.shells.push(shell.clone());
            view.tabs
                .entry("root".into())
                .or_default()
                .add_shell(&shell);
            view.state = Some(state);
            view.panes.show(crate::panes::Tab {
                workspace: "root".into(),
                id: shell.id,
            });
            view.managed = true;
            view.presented = false;
            view.begin_shell_rename("root.1", window, cx);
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
        server,
    }
}
fn wait_for(cx: &mut TestAppContext, predicate: impl Fn(&gpui_kit::App) -> bool) {
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| predicate(cx)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "rename did not reach the expected state"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn typing_and_enter_send_rename_and_preserve_the_title_through_sync(cx: &mut TestAppContext) {
    let setup = setup(cx);
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.press("cmd-a", cx);
        window.input("Build logs", cx);
        assert_eq!(
            setup
                .view
                .read(cx)
                .rename_shell
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .as_ref(),
            "Build logs"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            setup
                .view
                .read(cx)
                .rename_shell
                .as_ref()
                .is_some_and(|rename| rename.pending),
            "Enter dismissed the dialog instead of submitting the rename"
        );
    })
    .unwrap();
    wait_for(cx, |_| setup.server.requests.lock().unwrap().len() == 1);
    assert_eq!(
        setup.server.requests.lock().unwrap()[0],
        serde_json::json!({"title":"Build logs"})
    );
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.press("enter", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            setup
                .view
                .read(cx)
                .rename_shell
                .as_ref()
                .is_some_and(|rename| rename.pending)
        );
    })
    .unwrap();
    setup.server.release.store(true, Ordering::Release);
    wait_for(cx, |cx| setup.view.read(cx).rename_shell.is_none());
    setup.view.update(cx, |view, cx| {
        assert_eq!(view.tabs["root"].get("root.1").unwrap().title, "Build logs");
        view.sync_workspace_ui(cx);
        assert_eq!(
            view.tabs["root"].get("root.1").unwrap().title,
            "Build logs",
            "a stale shell sync overwrote the acknowledged rename"
        );
        view.state.as_mut().unwrap().root.shells[0].title = "Build logs".into();
        view.sync_workspace_ui(cx);
        assert_eq!(view.tabs["root"].get("root.1").unwrap().title, "Build logs");
    });
    assert_eq!(setup.server.requests.lock().unwrap().len(), 1);
}

#[gpui_kit::test]
fn escape_in_the_rename_field_cancels_without_a_request(cx: &mut TestAppContext) {
    let setup = setup(cx);
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.press("cmd-a", cx);
        window.input("Discard me", cx);
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.read(|cx| {
        assert!(setup.view.read(cx).rename_shell.is_none());
        assert_eq!(
            setup.view.read(cx).tabs["root"]
                .get("root.1")
                .unwrap()
                .title,
            "Shell 1"
        );
    });
    assert!(setup.server.requests.lock().unwrap().is_empty());
}
