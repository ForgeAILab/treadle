use super::*;
use core::prelude::v1::test;
use gpui_kit::test::TestWindowExt;
use std::io::{Read, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Fixture {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.thread.take().unwrap().join().unwrap();
    }
}

fn fixture() -> (Endpoint, Fixture) {
    let listener = daemon::socket_test_support::Listener::bind().unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = Endpoint::unix(listener.path());
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let thread = std::thread::spawn(move || {
        while !stopping.load(Ordering::Acquire) {
            let Ok((mut socket, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            let request = String::from_utf8_lossy(&request);
            let route = request.split_whitespace().nth(1).unwrap_or_default();
            let body = match route {
                "/api/server" => serde_json::json!({"pid":1234,"build_id":crate::build_id::BUILD_ID,
                    "started_at":1,"socket":"/fixture/server.sock","lease_state":"connected","busy_agents":1}),
                "/api/projects" => serde_json::json!({"projects":[
                    {"id":"one","repo":"/fixture/first","name":"First","state":"working","busy_agents":1},
                    {"id":"two","repo":"/fixture/second","name":"Second","state":"open","busy_agents":0}
                ]}),
                "/api/state" => serde_json::json!({"repo":"/fixture/first"}),
                "/api/profiles" | "/api/skills" => serde_json::json!([]),
                _ => serde_json::json!({}),
            }.to_string();
            let _ = write!(
                socket,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (
        endpoint,
        Fixture {
            stop,
            thread: Some(thread),
        },
    )
}

#[gpui_kit::test]
fn two_tenants_render_in_app_order_with_server_facts_and_accessible_actions(
    cx: &mut TestAppContext,
) {
    let (endpoint, _fixture) = fixture();
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::workbench::init(endpoint.clone().project("one"), cx);
        let contexts: Vec<_> = [("two", "Second"), ("one", "First")]
            .into_iter()
            .map(|(id, name)| crate::workbench::ProjectContext {
                name: name.into(),
                endpoint: endpoint.clone().project(id),
                connection: crate::workbench::Connection::Connected,
            })
            .collect();
        crate::workbench::selected(Some(contexts[1].clone()), cx);
        crate::workbench::projects(contexts, cx);
    });
    let mut settings = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = Settings::new(endpoint.clone().project("one"), window, cx);
            view.select_launch_page("projects", cx);
            view
        });
        settings = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let settings = settings.unwrap();
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        if cx.read(|cx| settings.read(cx).projects.read(cx).loaded) {
            break;
        }
        assert!(Instant::now() < deadline, "private fixture did not load");
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("server-state").label(), Some("Connected"));
        assert!(
            window
                .find("server-row-detail")
                .label()
                .unwrap()
                .contains("pid 1234")
        );
        assert_eq!(window.find("restart-server").disabled(), Some(true));
        for (id, name, path, state) in [
            ("one", "First", "/fixture/first", "1 working"),
            ("two", "Second", "/fixture/second", "Open"),
        ] {
            assert_eq!(
                window
                    .find(SharedString::from(format!("project-{id}")))
                    .label(),
                Some(name)
            );
            assert_eq!(
                window
                    .find(SharedString::from(format!("project-{id}-detail")))
                    .label(),
                Some(path)
            );
            assert_eq!(
                window
                    .find(SharedString::from(format!("project-{id}-state")))
                    .label(),
                Some(state)
            );
            for (action, label) in [
                ("config", format!("Open config for {name}")),
                ("reveal", format!("Reveal {name} in Finder")),
                ("close", format!("Close {name}")),
            ] {
                let button = window.find(SharedString::from(format!("project-{id}-{action}")));
                assert_eq!(button.label(), Some(label.as_str()));
                assert_eq!(button.bounds().size, size(px(ROW), px(ROW)));
            }
        }
        assert!(
            window.find("project-two").bounds().origin.y
                < window.find("project-one").bounds().origin.y
        );
        assert!(
            window.find("project-one").bounds().size.height
                <= px(SETTINGS_ROW_PADDING * 2.
                    + SETTINGS_ROW_LINE_HEIGHT * 2.
                    + SETTINGS_ROW_DESCRIPTION_GAP
                    + 1.)
        );
    })
    .unwrap();
    let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = actions.clone();
    cx.update(|cx| {
        App::on_action(cx, move |action: &crate::workbench::ManageProject, _| {
            seen.borrow_mut().push(action.clone())
        });
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.click("settings-open-folder", cx);
        window.click("project-two-close", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt(), "idle close must not ask");
    assert!(
        actions
            .borrow()
            .iter()
            .any(|action| action.operation == "open")
    );
    assert!(
        actions
            .borrow()
            .iter()
            .any(|action| action.operation == "close"
                && action.endpoint == endpoint.clone().project("two").url())
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.click("project-one-close", cx)
    })
    .unwrap();
    assert!(cx.has_pending_prompt());
    assert!(
        format!("{:?}", cx.pending_prompt())
            .contains("1 agents are working in First. Closing pauses them.")
    );
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(
        !actions
            .borrow()
            .iter()
            .any(|action| action.operation == "close"
                && action.endpoint == endpoint.clone().project("one").url())
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.click("project-one-close", cx)
    })
    .unwrap();
    cx.simulate_prompt_answer("Close project");
    cx.run_until_parked();
    assert!(
        actions
            .borrow()
            .iter()
            .any(|action| action.operation == "close"
                && action.endpoint == endpoint.clone().project("one").url())
    );
    cx.update_window(window.into(), |_, window, cx| {
        settings.update(cx, |view, cx| {
            view.projects.update(cx, |view, cx| {
                view.info.as_mut().unwrap().busy_agents = 0;
                cx.notify();
            })
        });
        window.render_frame(cx);
        assert_ne!(window.find("restart-server").disabled(), Some(true));
        window.click("restart-server", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        actions
            .borrow()
            .iter()
            .any(|action| action.operation == "restart"
                && action.endpoint == endpoint.clone().project("one").url())
    );
    for (connection, label) in [
        (crate::workbench::Connection::Reconnecting, "Reconnecting…"),
        (crate::workbench::Connection::Stopped, "Server stopped"),
    ] {
        cx.update(|cx| {
            let contexts: Vec<_> = [("two", "Second"), ("one", "First")]
                .into_iter()
                .map(|(id, name)| crate::workbench::ProjectContext {
                    name: name.into(),
                    endpoint: endpoint.clone().project(id),
                    connection,
                })
                .collect();
            crate::workbench::projects(contexts, cx);
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("server-state").label(), Some(label));
            if connection == crate::workbench::Connection::Reconnecting {
                assert_eq!(window.find("restart-server").disabled(), Some(true));
            } else {
                let start = window.find("start-server");
                assert_eq!(start.label(), Some("Start server"));
                assert_ne!(start.disabled(), Some(true), "enabled when Stopped");
                window.click("start-server", cx);
            }
        })
        .unwrap();
    }
    cx.run_until_parked();
    assert!(
        actions
            .borrow()
            .iter()
            .any(|action| action.operation == "start"
                && action.endpoint == endpoint.clone().project("one").url())
    );
}

#[test]
fn close_prompt_uses_the_selected_tenant() {
    let tenant: Tenant = serde_json::from_value(serde_json::json!({"id":"one","repo":"/fixture/first","name":"First","state":"needs_you","busy_agents":3})).unwrap();
    assert_eq!(tenant.label(), "Needs you");
    assert_eq!(
        tenant.confirmation().as_deref(),
        Some("3 agents are working in First. Closing pauses them.")
    );
    let mut idle = tenant.clone();
    idle.busy_agents = 0;
    assert!(idle.confirmation().is_none());
}
