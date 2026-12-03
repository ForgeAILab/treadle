mod memory;
mod merge;
mod pages;
mod scopes;

use super::*;
use crate::settings::Settings;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, Render, TestAppContext, Window, WindowHandle,
};
use std::io::{Read, Write};
use std::time::Instant;

struct UnpaintedSettings {
    settings: Entity<Settings>,
}

impl Render for UnpaintedSettings {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::div()
    }
}

fn server(
    requests: usize,
    mut response: impl FnMut(&str) -> (&'static str, String) + Send + 'static,
) -> (Endpoint, std::thread::JoinHandle<()>) {
    server_with_body(requests, move |route, _| response(route))
}

fn server_with_body(
    requests: usize,
    mut response: impl FnMut(&str, &str) -> (&'static str, String) + Send + 'static,
) -> (Endpoint, std::thread::JoinHandle<()>) {
    let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
    let endpoint = Endpoint::unix(listener.path());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        for received in 0..requests {
            let deadline = crate::test_wait::deadline();
            let (mut socket, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "expected {requests} requests, received {received}"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("fixture listener failed: {error}"),
                }
            };
            let (route, request_body) = read_request(&mut socket);
            let (status, body) = response(&route, &request_body);
            write!(
                socket,
                "HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (endpoint, server)
}

fn response(route: &str) -> (&'static str, String) {
    (
        "200 OK",
        match route {
            "/api/state" => r#"{"repo":"/fixture/project"}"#,
            "/api/config/scopes" | "/api/config" => r#"{"max_workers":7}"#,
            "/api/profiles" | "/api/skills" => "[]",
            "/api/models" => "{}",
            route => panic!("unexpected route: {route}"),
        }
        .into(),
    )
}

fn unpainted_settings(
    cx: &mut TestAppContext,
    endpoint: Endpoint,
) -> (WindowHandle<UnpaintedSettings>, Entity<Settings>) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
        let mut settings = None;
        let window = cx
            .open_window(Default::default(), |window, cx| {
                // Hold back the window association that normally arrives with EntityCreated.
                let reservation = cx.reserve_entity();
                let view = cx.insert_entity(reservation, |cx| Settings::new(endpoint, window, cx));
                settings = Some(view.clone());
                cx.new(|_| UnpaintedSettings { settings: view })
            })
            .unwrap();
        (window, settings.unwrap())
    })
}

fn wait_settled(cx: &mut TestAppContext, settings: &Entity<Settings>) {
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            let view = settings.read(cx);
            !view.load_state.busy() && !view.skills_busy
        }) || Instant::now() >= deadline
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.read(|cx| {
        let view = settings.read(cx);
        assert!(
            !view.load_state.busy(),
            "the receiver abandoned a live Settings entity"
        );
        assert!(!view.skills_busy, "agent skills never finished");
        assert!(view.load_pending.is_empty());
    });
}

fn history_state(title: &str) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/data/state-multiagent.json")).unwrap();
    value["tasks"].as_array_mut().unwrap().truncate(2);
    value["tasks"][0]["title"] = title.into();
    for task in value["tasks"].as_array_mut().unwrap() {
        task["settled"] = true.into();
        task["settled_at"] = 1000.into();
    }
    value.to_string()
}

#[gpui_kit::test]
fn escape_closes_each_profile_picker_and_keeps_settings_open(cx: &mut TestAppContext) {
    let (endpoint, server) = server(5, response);
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.edit(Some("codex".into()), window, cx);
                let editor = view.editor.clone().unwrap();
                for field in ["agent", "approval", "model"] {
                    let picker = editor.update(cx, |editor, _| match field {
                        "agent" => editor.agent.clone(),
                        "approval" => editor.approval.clone(),
                        _ => editor.suggestions.clone(),
                    });
                    picker.update(cx, |picker, cx| picker.open(window, cx));
                    view.escape(window, cx);
                    assert!(!picker.read(cx).is_open());
                    assert!(view.editor.is_some());
                }
            })
        })
        .unwrap();
    window
        .update(cx, |_, _, _| ())
        .expect("Settings remains open");
    server.join().unwrap();
}

#[gpui_kit::test]
fn broken_config_retains_values_and_restore_clears_the_banner(cx: &mut TestAppContext) {
    let (endpoint, server) = server(6, move |route| {
        if matches!(route, "/api/config/scopes" | "/api/config/recover") {
            let broken = route == "/api/config/scopes";
            let config = serde_json::json!({"max_workers":9,"_layers":{
                "global":{},"project":{"max_workers":9},"global_effective":{},
                "global_path":"/fixture/global/config.json","project_path":"/fixture/project/config.json",
                "errors":if broken {vec!["config.json has an error on line 2"]} else {vec![]},
                "issues":if broken {vec![serde_json::json!({"scope":"project","path":"/fixture/project/config.json","line":2,"message":"expected value","can_restore":true})]} else {vec![]}
            }});
            return ("200 OK", config.to_string());
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                assert_eq!(view.draft.max_workers, 9);
                assert!(view.busy());
                assert_eq!(view.draft.layers.as_ref().unwrap().errors.len(), 1);
                view.recover_config("project", "restore", window, cx);
            })
        })
        .unwrap();
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| !settings.read(cx).recovery_busy) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.read(|cx| {
        let view = settings.read(cx);
        assert!(!view.busy());
        assert_eq!(view.draft.max_workers, 9);
        assert!(view.draft.layers.as_ref().unwrap().errors.is_empty());
    });
    server.join().unwrap();
}

#[gpui_kit::test]
fn settled_history_switches_projects_and_rejects_late_report_results(cx: &mut TestAppContext) {
    let (ready, waiting) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    let (a, old_server) = server(7, move |route| match route {
        "/api/state" => ("200 OK", history_state("Old project history")),
        "/api/tasks/t1/report" => {
            ready.send(()).unwrap();
            held.recv().unwrap();
            (
                "200 OK",
                r#"{"merged":false,"diff":{"files":1,"insertions":3,"deletions":1}}"#.into(),
            )
        }
        route => response(route),
    });
    let (window, settings) = unpainted_settings(cx, a.clone());
    wait_settled(cx, &settings);
    window
        .update(cx, |host, _, cx| {
            host.settings.update(cx, |view, cx| {
                view.project_available = true;
                view.select_page(super::super::Page::Settled, cx);
            })
        })
        .unwrap();
    cx.run_until_parked();
    waiting.recv_timeout(crate::test_wait::LIMIT).unwrap();
    let (b, new_server) = server(7, |route| match route {
        "/api/state" => ("200 OK", history_state("New project history")),
        "/api/tasks/t1/report" => (
            "200 OK",
            r#"{"merged":true,"diff":{"files":2,"insertions":9,"deletions":2}}"#.into(),
        ),
        route => response(route),
    });
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.switch_project(
                    Some(crate::workbench::ProjectContext {
                        name: "new project".into(),
                        endpoint: b.clone(),
                        connection: crate::workbench::Connection::Connected,
                    }),
                    Box::new(|_| {}),
                    window,
                    cx,
                );
                assert!(view.settled.tasks.is_empty());
            })
        })
        .unwrap();
    wait_settled(cx, &settings);
    let deadline = crate::test_wait::deadline();
    while cx.read(|cx| settings.read(cx).settled.loading) {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "history loaded");
        std::thread::sleep(Duration::from_millis(5));
    }
    release.send(()).unwrap();
    old_server.join().unwrap();
    new_server.join().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    cx.run_until_parked();
    cx.read(|cx| {
        let view = settings.read(cx);
        assert_eq!(view.endpoint, b);
        assert_eq!(view.settled.tasks.len(), 2);
        assert_eq!(view.settled.tasks[0].title, "New project history");
        assert!(view.settled.facts(&view.settled.tasks[1]).unwrap().merged);
        assert_eq!(
            view.settled
                .facts(&view.settled.tasks[1])
                .unwrap()
                .diff
                .insertions,
            9
        );
        assert!(view.settled.error.is_none());
    });
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    window
        .update(cx, |host, window, cx| {
            window.activate_window();
            let targets = opened.clone();
            gpui_kit::App::on_action(
                cx,
                move |target: &crate::workbench::RevealSettledTask, _| {
                    targets.borrow_mut().push(target.clone());
                },
            );
            host.settings.update(cx, |view, cx| {
                view.open_settled_report("t2", cx);
                view.open_settled_report("missing", cx);
                view.settled_search.update(cx, |input, cx| {
                    input.set_value("new pro", window, cx);
                    cx.emit(gpui_cn::InputEvent::Change);
                });
            });
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        *opened.borrow(),
        [crate::workbench::RevealSettledTask {
            endpoint: b.url(),
            task: "t2".into(),
        }]
    );
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                assert_eq!(view.settled_query, "new pro");
                assert_eq!(view.settled.filtered(&view.settled_query).len(), 1);
                view.escape(window, cx);
                assert!(view.settled_query.is_empty());
                assert_eq!(view.settled.filtered(&view.settled_query).len(), 2);
                view.query = "archive".into();
                view.search_changed(window, cx);
                assert_eq!(view.nav_selection, (super::super::Page::Settled, None));
                assert!(
                    !view
                        .search_entries()
                        .iter()
                        .any(|entry| entry.title == "New project history")
                );
            })
        })
        .unwrap();
}

#[gpui_kit::test]
fn sidebar_search_keeps_project_scope_until_an_app_wide_hit(cx: &mut TestAppContext) {
    use super::super::pages::Page;
    let (endpoint, server) = server(5, response);
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                let pages: Vec<_> = view
                    .nav_entries()
                    .into_iter()
                    .filter(|(_, section)| section.is_none())
                    .map(|(page, _)| page)
                    .collect();
                for page in [Page::Profiles, Page::Review, Page::Workspaces] {
                    assert!(pages.contains(&page));
                }
                for page in [
                    Page::Permissions,
                    Page::Skills,
                    Page::Delivery,
                    Page::Terminal,
                ] {
                    assert!(!pages.contains(&page));
                }
                view.query = "review".into();
                view.search_changed(window, cx);
                assert!(view.nav_entries().iter().all(|(page, _)| !page.app_wide()));
                assert_eq!(view.page, Page::Review);
                assert!(!view.app_scope);
                view.query = "permissions".into();
                view.search_changed(window, cx);
                assert!(view.nav_entries().iter().all(|(page, _)| page.app_wide()));
                assert_eq!(view.page, Page::Permissions);
                assert!(view.app_scope);
                view.query.clear();
                view.search_changed(window, cx);
                assert!(view.nav_entries().contains(&(Page::Review, None)));
            })
        })
        .unwrap();
    server.join().unwrap();
}

#[gpui_kit::test]
fn sidebar_project_picker_switches_settings_without_moving_the_workspace(cx: &mut TestAppContext) {
    use crate::workbench::{self, Connection, ProjectContext};
    let (a, old_server) = server(5, response);
    let (b, new_server) = server(5, |route| {
        if matches!(route, "/api/config/scopes" | "/api/config") {
            ("200 OK", r#"{"max_workers":12}"#.into())
        } else {
            response(route)
        }
    });
    let (window, settings) = unpainted_settings(cx, a.clone());
    wait_settled(cx, &settings);
    window
        .update(cx, |_, _, cx| {
            workbench::projects(
                vec![
                    ProjectContext {
                        name: "alpha".into(),
                        endpoint: a.clone(),
                        connection: Connection::Connected,
                    },
                    ProjectContext {
                        name: "beta".into(),
                        endpoint: b.clone(),
                        connection: Connection::Connected,
                    },
                ],
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |host, _, cx| {
            host.settings.update(cx, |view, cx| {
                view.project_picker.update(cx, |picker, cx| {
                    picker.set_selected([b.url()], cx);
                })
            });
        })
        .unwrap();
    wait_settled(cx, &settings);
    cx.read(|cx| {
        assert_eq!(settings.read(cx).endpoint, b);
        assert_eq!(settings.read(cx).project_name, "beta");
        assert_eq!(settings.read(cx).baseline.as_ref().unwrap().max_workers, 12);
        assert_eq!(cx.global::<workbench::Workbench>().endpoint, a);
    });
    old_server.join().unwrap();
    new_server.join().unwrap();
}

#[gpui_kit::test]
fn keyboard_navigation_and_escape_restore_the_unfiltered_tree_before_closing(
    cx: &mut TestAppContext,
) {
    use super::super::pages::Page;
    use gpui_kit::{KeyDownEvent, Keystroke};
    let (endpoint, server) = server(5, response);
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                let roots = view
                    .nav_entries()
                    .iter()
                    .filter(|(_, section)| section.is_none())
                    .count();
                view.search
                    .update(cx, |search, cx| search.set_value("review", window, cx));
                view.query = "review".into();
                view.search_changed(window, cx);
                assert_eq!(view.page, Page::Review);
                assert!(
                    view.nav_entries().iter().all(|(page, _)| matches!(
                        page,
                        Page::Review | Page::Monitor | Page::Merge
                    ))
                );
                let key = |key| KeyDownEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                };
                view.nav_key(&key("down"), window, cx);
                assert_eq!(view.page, Page::Monitor);
                view.focus.focus(window, cx);
                view.nav_key(&key("left"), window, cx);
                assert!(view.collapsed.contains(&Page::Monitor));
                view.nav_key(&key("right"), window, cx);
                assert!(!view.collapsed.contains(&Page::Monitor));
                view.escape(window, cx);
                assert!(view.search.read(cx).value().is_empty());
                assert!(view.query.is_empty());
                assert_eq!(
                    view.nav_entries()
                        .iter()
                        .filter(|(_, section)| section.is_none())
                        .count(),
                    roots
                );
                assert_eq!(
                    view.nav_entries().len(),
                    roots + Page::Monitor.sections().len()
                );
                assert!(
                    Page::ALL
                        .into_iter()
                        .filter(|page| *page != Page::Monitor)
                        .all(|page| view.collapsed.contains(&page))
                );
            })
        })
        .unwrap();
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| view.escape(window, cx))
        })
        .unwrap();
    assert!(window.update(cx, |_, _, _| ()).is_err());
    server.join().unwrap();
}

#[gpui_kit::test]
fn results_before_the_first_render_do_not_abandon_the_load(cx: &mut TestAppContext) {
    let (endpoint, server) = server(5, response);
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    cx.read(|cx| {
        let view = settings.read(cx);
        assert!(
            !view.load_state.busy(),
            "the receiver abandoned a live Settings entity before its first render"
        );
        assert!(view.error.is_none(), "{:?}", view.error);
        assert_eq!(view.baseline.as_ref().unwrap().max_workers, 7);
        assert!(!view.skills_busy);
    });
    window
        .update(cx, |host, _, _| assert_eq!(host.settings, settings))
        .unwrap();
    server.join().unwrap();
}

#[gpui_kit::test]
fn superseded_load_cannot_hold_up_or_overwrite_the_new_project(cx: &mut TestAppContext) {
    let (ready, waiting) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    let mut blocked = false;
    let (old_endpoint, old_server) = server(5, move |route| {
        if !blocked {
            blocked = true;
            ready.send(()).unwrap();
            held.recv().unwrap();
        }
        if matches!(route, "/api/config/scopes" | "/api/config") {
            ("200 OK", r#"{"max_workers":2}"#.into())
        } else {
            response(route)
        }
    });
    let (window, settings) = unpainted_settings(cx, old_endpoint);
    cx.run_until_parked();
    waiting.recv_timeout(crate::test_wait::LIMIT).unwrap();
    let (endpoint, new_server) = server(5, response);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.switch_project(
                    Some(crate::workbench::ProjectContext {
                        name: "new project".into(),
                        endpoint,
                        connection: crate::workbench::Connection::Connected,
                    }),
                    Box::new(|_| {}),
                    window,
                    cx,
                )
            });
        })
        .unwrap();
    wait_settled(cx, &settings);
    cx.read(|cx| assert_eq!(settings.read(cx).baseline.as_ref().unwrap().max_workers, 7));
    release.send(()).unwrap();
    old_server.join().unwrap();
    new_server.join().unwrap();
    // Closing the old sockets precedes their worker threads delivering late results.
    std::thread::sleep(Duration::from_millis(30));
    cx.run_until_parked();
    cx.read(|cx| {
        let view = settings.read(cx);
        assert_eq!(view.baseline.as_ref().unwrap().max_workers, 7);
        assert!(view.error.is_none());
        assert!(!view.load_state.busy());
    });
}

#[gpui_kit::test]
fn partial_failure_finishes_and_retry_preserves_the_edited_config(cx: &mut TestAppContext) {
    let configs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let read_configs = configs.clone();
    let mut profiles = 0;
    let (endpoint, server) = server(7, move |route| {
        if matches!(route, "/api/config/scopes" | "/api/config") {
            read_configs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        if route == "/api/profiles" {
            profiles += 1;
            if profiles == 1 {
                return (
                    "503 Unavailable",
                    r#"{"error":"profiles unavailable"}"#.into(),
                );
            }
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    cx.read(|cx| {
        let view = settings.read(cx);
        assert!(matches!(
            view.load_state,
            crate::settings::ConfigLoad::Failed { .. }
        ));
        assert!(
            view.error
                .as_deref()
                .unwrap()
                .contains("profiles unavailable")
        );
        assert_eq!(view.baseline.as_ref().unwrap().max_workers, 7);
    });
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.draft.max_workers = 12;
                view.load(window, cx);
            });
        })
        .unwrap();
    wait_settled(cx, &settings);
    cx.read(|cx| {
        let view = settings.read(cx);
        assert_eq!(view.draft.max_workers, 12);
        assert!(view.error.is_none());
    });
    assert_eq!(configs.load(std::sync::atomic::Ordering::SeqCst), 1);
    server.join().unwrap();
}

fn receive<T>(updates: &Receiver<T>) -> T {
    let deadline = Instant::now() + TIMEOUT + Duration::from_secs(5);
    loop {
        if let Ok(update) = updates.try_recv() {
            return update;
        }
        assert!(
            Instant::now() < deadline,
            "Settings request never completed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn path(socket: &mut std::os::unix::net::UnixStream) -> String {
    read_request(socket).0
}

fn read_request(socket: &mut std::os::unix::net::UnixStream) -> (String, String) {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    let request = String::from_utf8(request).unwrap();
    let length = request
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|length| length.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    socket.read_exact(&mut body).unwrap();
    (
        request.split_whitespace().nth(1).unwrap().into(),
        String::from_utf8(body).unwrap(),
    )
}

#[test]
fn slow_profiles_time_out_with_retry_while_other_settings_load_and_stay_loaded() {
    let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
    let endpoint = Endpoint::unix(listener.path());
    let server = std::thread::spawn(move || {
        let mut handlers = Vec::new();
        let mut profiles_seen = false;
        for _ in 0..5 {
            let (mut socket, _) = listener.accept().unwrap();
            let route = path(&mut socket);
            let stall = route == "/api/profiles" && !profiles_seen;
            profiles_seen |= route == "/api/profiles";
            handlers.push(std::thread::spawn(move || {
                if stall {
                    let mut byte = [0];
                    assert_eq!(socket.read(&mut byte).unwrap(), 0);
                    return;
                }
                let body = match route.as_str() {
                    "/api/state" => r#"{"repo":"/fixture/project"}"#,
                    "/api/config/scopes" => r#"{"max_workers":7}"#,
                    "/api/profiles" => "[]",
                    "/api/models" => "{}",
                    _ => panic!("unexpected route: {route}"),
                };
                write!(
                    socket,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }));
        }
        for handler in handlers {
            handler.join().unwrap();
        }
    });
    let start_time = Instant::now();
    let updates = start(endpoint.clone(), Part::ALL.to_vec(), 1);
    let mut config = None;
    let mut failed = Vec::new();
    for index in 0..4 {
        let (part, result) = receive(&updates);
        match result {
            Ok(Loaded::Config(loaded)) => config = Some(loaded),
            Ok(_) => {}
            Err(error) => {
                assert_eq!(index, 3, "one slow request held up successful results");
                assert_eq!(part, Part::Profiles);
                assert_eq!(error, "Couldn't read agent profiles (timed out)");
                failed.push(part);
            }
        }
    }
    assert!(start_time.elapsed() >= Duration::from_secs(9));
    let mut state = super::super::ConfigLoad::default();
    state.start();
    state.finish(failed.is_empty(), true);
    assert!(matches!(state, super::super::ConfigLoad::Failed { .. }));
    assert!(!state.busy(), "Retry must be available after timeout");
    let mut config = config.unwrap();
    assert_eq!(config.max_workers, 7);
    config.max_workers = 12;
    let retry = start(endpoint, failed, 2);
    assert!(matches!(
        receive(&retry),
        (Part::Profiles, Ok(Loaded::Profiles(_)))
    ));
    assert_eq!(
        config.max_workers, 12,
        "retry must not replace the loaded draft"
    );
    server.join().unwrap();
}

#[test]
fn deadlines_cover_incomplete_trickling_responses_and_name_each_resource() {
    for (route, name) in [
        ("/api/state", "project folder"),
        ("/api/config/scopes", "settings"),
        ("/api/profiles", "agent profiles"),
        ("/api/models", "model suggestions"),
        ("/api/skills", "agent skills"),
    ] {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            assert_eq!(path(&mut socket), route);
            while socket.write_all(b" ").is_ok() {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let error =
            request::<serde_json::Value>(&endpoint, route, name, Duration::from_millis(100))
                .unwrap_err();
        assert_eq!(error, format!("Couldn't read {name} (timed out)"));
        server.join().unwrap();
    }
}
