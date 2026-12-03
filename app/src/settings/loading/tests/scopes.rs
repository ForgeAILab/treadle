use super::*;
use crate::settings::{Config, Layers, pages::Page};
use crate::workbench::{self, Connection, ProjectContext};
use gpui_kit::{Focusable as _, point, px};
use serde_json::{Value, json};

fn layered(global: &Value, project: &Value) -> Config {
    let mut effective = serde_json::to_value(Config::default()).unwrap();
    for (key, value) in global.as_object().unwrap() {
        effective[key] = value.clone();
    }
    let mut config: Config = serde_json::from_value(effective.clone()).unwrap();
    config.max_workers = project["max_workers"].as_u64().unwrap() as usize;
    config.layers = Some(Layers {
        global: global.clone(),
        project: project.clone(),
        global_effective: effective,
        global_path: "/fixture/home/config.json".into(),
        project_path: "/fixture/project/.treadle/config.json".into(),
        errors: vec![],
        issues: vec![],
        project_effective: None,
    });
    config.scoped(false)
}

#[gpui_kit::test]
fn collision_edits_after_switching_scopes_save_only_the_selected_fields(cx: &mut TestAppContext) {
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = writes.clone();
    let global =
        json!({"max_workers":3,"profiles":{},"collisions":{"mode":"off","ignore":["global/**"]}});
    let mut project = json!({"max_workers":9,"profiles":{}});
    let (endpoint, server) = server_with_body(7, move |route, body| {
        if route != "/api/config/scopes" {
            return response(route);
        }
        if !body.is_empty() {
            let edit: Value = serde_json::from_str(body).unwrap();
            assert_eq!(edit["scope"], "project");
            for patch in edit["patches"].as_array().unwrap() {
                let path = patch["path"].as_array().unwrap();
                assert_eq!(path[0], "collisions");
                if project["collisions"].is_null() {
                    project["collisions"] = json!({});
                }
                project["collisions"][path[1].as_str().unwrap()] = patch["value"].clone();
                seen.lock().unwrap().push(patch.clone());
            }
        }
        (
            "200 OK",
            serde_json::to_string(&layered(&global, &project)).unwrap(),
        )
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.select_page(Page::Workspaces, cx);
                view.switch_scope(true, window, cx);
                view.sync_scope(window, cx);
                assert_eq!(view.draft.collisions.mode.value(), "off");
                assert!(view.row_matches("collisions-mode"));
                assert!(view.row_matches("collisions-ignore"));
                assert!(
                    view.nav_entries()
                        .contains(&(Page::Workspaces, Some("COLLISIONS")))
                );
                view.query = "overlap".into();
                assert!(view.row_matches("collisions-mode"));
                assert!(view.row_matches("collisions-ignore"));
                view.query.clear();
                view.switch_scope(false, window, cx);
                view.collision_mode.update(cx, |state, cx| {
                    state.set_selected(["show".into()], cx);
                    cx.emit(crate::settings::SelectEvent::Changed(vec!["show".into()]));
                });
            });
        })
        .unwrap();
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            settings
                .read(cx)
                .baseline
                .as_ref()
                .unwrap()
                .collisions
                .mode
                .value()
                == "show"
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "collision mode did not save");
        std::thread::sleep(Duration::from_millis(5));
    }
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.collision_ignore.update(cx, |input, cx| {
                    input.set_value("src/generated/**\n\n*.lock", window, cx);
                    cx.emit(crate::settings::InputEvent::Blur);
                });
            });
        })
        .unwrap();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            settings
                .read(cx)
                .baseline
                .as_ref()
                .unwrap()
                .collisions
                .ignore
                == ["src/generated/**", "*.lock"]
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "collision ignore did not save");
        std::thread::sleep(Duration::from_millis(5));
    }
    server.join().unwrap();
    assert_eq!(
        *writes.lock().unwrap(),
        [
            json!({"path":["collisions","mode"],"value":"show","remove":false}),
            json!({"path":["collisions","ignore"],"value":["src/generated/**","*.lock"],"remove":false}),
        ]
    );
}

#[gpui_kit::test]
fn project_search_opens_app_pages_in_all_projects_and_keeps_row_anchors(cx: &mut TestAppContext) {
    let (endpoint, server) = server(5, |route| {
        if route == "/api/config/scopes" {
            return (
                "200 OK",
                serde_json::to_string(&layered(
                    &json!({"max_workers":3,"profiles":{}}),
                    &json!({"max_workers":9,"profiles":{}}),
                ))
                .unwrap(),
            );
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                for (query, page, row) in [
                    ("Screen Recording", Page::Permissions, "Screen Recording"),
                    ("Claude Code", Page::Skills, "claude-skills"),
                    ("Font size", Page::Terminal, "terminal-font_size"),
                    (
                        "Test desktop notifications",
                        Page::Delivery,
                        "test-notifications",
                    ),
                ] {
                    view.query.clear();
                    view.switch_scope(false, window, cx);
                    assert!(!view.app_scope);
                    assert!(!view.nav_entries().iter().any(|(entry, _)| entry.app_wide()));
                    assert!(view.search_entries().iter().any(|entry| entry.page == page));
                    view.query = query.into();
                    view.search_changed(window, cx);
                    assert!(view.app_scope, "{query}");
                    assert_eq!(view.page, page, "{query}");
                    assert_eq!(view.nav_selection.0, page);
                    assert!(view.row_anchors.contains_key(&format!("{page:?}/{row}")));
                    assert_eq!(view.query, query);
                    assert!(view.draft.global);
                    assert!(view.nav_entries().iter().any(|(entry, _)| *entry == page));
                }
            });
        })
        .unwrap();
    server.join().unwrap();
}

#[gpui_kit::test]
fn scope_switch_preserves_page_scroll_and_profile_anchor_ids(cx: &mut TestAppContext) {
    let (endpoint, server) = server(5, |route| {
        if route == "/api/config/scopes" {
            return ("200 OK", serde_json::to_string(&layered(
                &json!({"max_workers":3,"profiles":{"shared":{"agent":"codex","about":"Global recipe"}}}),
                &json!({"max_workers":9,"profiles":{"local":{"agent":"claude"}}}),
            )).unwrap());
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                assert!(!view.app_scope);
                view.select_page(Page::Monitor, cx);
                view.project_picker.focus_handle(cx).focus(window, cx);
                view.scrolls[&Page::Monitor].set_offset(point(px(0.), px(-80.)));
                view.switch_scope(true, window, cx);
                assert!(view.project_picker.focus_handle(cx).is_focused(window));
                assert_eq!(view.page, Page::Monitor);
                assert_eq!(view.scrolls[&Page::Monitor].offset().y, px(-80.));
                assert!(view.draft.global);
                assert_eq!(view.draft.max_workers, 3);
                assert_eq!(
                    view.config_path().unwrap().to_str(),
                    Some("/fixture/home/config.json")
                );
                assert!(
                    !view
                        .search_entries()
                        .iter()
                        .any(|entry| entry.id == "profile-local")
                );
                view.query = "shared".into();
                view.search_changed(window, cx);
                assert_eq!(view.page, Page::Profiles);
                assert!(view.row_anchors.contains_key("Profiles/profile-shared"));
                view.query.clear();
                view.switch_scope(false, window, cx);
                assert_eq!(view.page, Page::Profiles);
                assert!(view.row_anchors.contains_key("Profiles/profile-shared"));
                assert!(
                    view.search_entries()
                        .iter()
                        .any(|entry| entry.id == "profile-local")
                );
                assert_eq!(
                    view.config_path().unwrap().to_str(),
                    Some("/fixture/project/.treadle/config.json")
                );
                view.select_page(Page::Terminal, cx);
                view.sync_scope(window, cx);
                assert!(view.app_scope);
                assert!(view.draft.global);
                view.switch_scope(true, window, cx);
                view.select_page(Page::Settled, cx);
                assert!(!view.app_scope);
                assert_eq!(view.page, Page::Settled);
                view.switch_scope(true, window, cx);
                assert_eq!(view.page, Page::Profiles);
                assert!(
                    view.nav_entries()
                        .iter()
                        .any(|(page, _)| *page == Page::Workspaces)
                );
                assert!(
                    view.search_entries()
                        .iter()
                        .filter(|entry| entry.page == Page::Workspaces)
                        .all(|entry| matches!(entry.section, "REQUESTS" | "COLLISIONS"))
                );
                for page in [Page::Projects] {
                    assert!(view.nav_entries().iter().any(|(entry, _)| *entry == page));
                    assert!(view.search_entries().iter().any(|entry| entry.page == page));
                    view.select_page(page, cx);
                    view.sync_scope(window, cx);
                    assert!(view.app_scope);
                    assert!(view.draft.global);
                    assert_eq!(
                        view.config_path().unwrap().to_str(),
                        Some("/fixture/home/config.json")
                    );
                    assert!(view.nav_entries().iter().any(|(entry, _)| *entry == page));
                    view.switch_scope(true, window, cx);
                    assert_eq!(view.page, Page::Projects);
                    assert!(view.draft.global);
                }
                view.open_for_project(
                    ProjectContext {
                        name: view.project_name.clone(),
                        endpoint: view.endpoint.clone(),
                        connection: Connection::Connected,
                    },
                    window,
                    cx,
                );
                assert!(!view.app_scope);
            })
        })
        .unwrap();
    server.join().unwrap();
}

#[gpui_kit::test]
fn project_picker_uses_name_select_and_combobox_for_one_two_and_six_projects(
    cx: &mut TestAppContext,
) {
    let (endpoint, server) = server(5, response);
    let (window, settings) = unpainted_settings(cx, endpoint.clone());
    wait_settled(cx, &settings);
    for count in [1, 2, 6, 0] {
        window
            .update(cx, |_, _, cx| {
                workbench::projects(
                    (0..count)
                        .map(|index| ProjectContext {
                            name: format!("project-{index}"),
                            endpoint: if index == 0 {
                                endpoint.clone()
                            } else {
                                Endpoint::parse(&format!("http://127.0.0.1:{}", 50000 + index))
                                    .unwrap()
                            },
                            connection: Connection::Connected,
                        })
                        .collect(),
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    assert_eq!(view.open_projects(cx).len(), count);
                    view.rebuild_project_picker(window, cx);
                    assert_eq!(view.project_picker.read(cx).is_searchable(), count > 5);
                    assert_eq!(view.project_picker.read(cx).entries().len(), count);
                    if count == 0 {
                        assert!(view.app_scope);
                        assert!(
                            !view
                                .nav_entries()
                                .iter()
                                .any(|(page, _)| *page == Page::Settled)
                        );
                    } else {
                        view.switch_scope(true, window, cx);
                        assert!(view.project_picker.read(cx).selected_value().is_none());
                        view.project_picker
                            .update(cx, |picker, cx| picker.set_selected([endpoint.url()], cx));
                    }
                })
            })
            .unwrap();
        cx.run_until_parked();
        if count > 0 {
            cx.read(|cx| assert!(!settings.read(cx).app_scope));
        }
    }
    server.join().unwrap();
}

#[gpui_kit::test]
fn monitor_edits_send_only_the_selected_scope_to_the_writer(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!(
        "treadle-scope-edit-{}-{}",
        std::process::id(),
        crate::workspace_report::now_ms()
    ));
    std::fs::create_dir(&root).unwrap();
    let global_path = root.join("global.json");
    let project_path = root.join("project.json");
    let original_global = r#"{"max_workers":3,"profiles":{}}"#;
    let original_project = r#"{"max_workers":9,"profiles":{}}"#;
    std::fs::write(&global_path, original_global).unwrap();
    std::fs::write(&project_path, original_project).unwrap();
    let files = [global_path.clone(), project_path.clone()];
    let (endpoint, server) = server_with_body(7, move |route, body| {
        if route != "/api/config/scopes" {
            return response(route);
        }
        let mut global_scope = false;
        if !body.is_empty() {
            let edit: Value = serde_json::from_str(body).unwrap();
            let index = match edit["scope"].as_str().unwrap() {
                "global" => 0,
                "project" => 1,
                scope => panic!("unexpected scope {scope}"),
            };
            global_scope = index == 0;
            let mut value: Value =
                serde_json::from_slice(&std::fs::read(&files[index]).unwrap()).unwrap();
            for patch in edit["patches"].as_array().unwrap() {
                assert_eq!(patch["path"], json!(["max_workers"]));
                value["max_workers"] = patch["value"].clone();
            }
            std::fs::write(&files[index], serde_json::to_vec(&value).unwrap()).unwrap();
        }
        let global = serde_json::from_slice(&std::fs::read(&files[0]).unwrap()).unwrap();
        let project = serde_json::from_slice(&std::fs::read(&files[1]).unwrap()).unwrap();
        (
            "200 OK",
            serde_json::to_string(&layered(&global, &project).scoped(global_scope)).unwrap(),
        )
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    for (global, workers) in [(true, 4), (false, 10)] {
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    view.select_page(Page::Monitor, cx);
                    view.switch_scope(global, window, cx);
                    view.workers.update(cx, |input, cx| {
                        input.set_value(workers.to_string(), window, cx)
                    });
                    view.commit_number("max-workers", window, cx);
                })
            })
            .unwrap();
        let deadline = crate::test_wait::deadline();
        loop {
            cx.run_until_parked();
            if cx.read(|cx| settings.read(cx).baseline.as_ref().unwrap().max_workers == workers) {
                break;
            }
            assert!(Instant::now() < deadline, "scope edit did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        if global {
            assert_eq!(
                std::fs::read_to_string(&project_path).unwrap(),
                original_project
            );
        }
        let saved: Value = serde_json::from_slice(&std::fs::read(&global_path).unwrap()).unwrap();
        assert_eq!(saved["max_workers"], 4);
    }
    let saved: Value = serde_json::from_slice(&std::fs::read(&project_path).unwrap()).unwrap();
    assert_eq!(saved["max_workers"], 10);
    server.join().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui_kit::test]
fn workspace_edits_after_all_projects_write_only_the_project(cx: &mut TestAppContext) {
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = writes.clone();
    let (endpoint, server) = server_with_body(9, move |route, body| {
        if route != "/api/config/scopes" {
            return response(route);
        }
        let mut project = json!({"max_workers":9,"profiles":{}});
        let mut global_scope = false;
        if !body.is_empty() {
            let edit: Value = serde_json::from_str(body).unwrap();
            assert_eq!(edit["scope"], "project");
            let mut writes = seen.lock().unwrap();
            writes.extend(edit["patches"].as_array().unwrap().iter().cloned());
            for patch in writes.iter() {
                let path = patch["path"].as_array().unwrap();
                if path.len() == 2 {
                    project[path[0].as_str().unwrap()][path[1].as_str().unwrap()] =
                        patch["value"].clone();
                } else {
                    project[path[0].as_str().unwrap()] = patch["value"].clone();
                }
            }
            global_scope = edit["scope"] == "global";
        }
        (
            "200 OK",
            serde_json::to_string(
                &layered(
                    &json!({"max_workers":3,"profiles":{},"worktree_setup":"global setup"}),
                    &project,
                )
                .scoped(global_scope),
            )
            .unwrap(),
        )
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.switch_scope(true, window, cx);
                view.select_page(Page::Workspaces, cx);
                view.sync_scope(window, cx);
                assert!(view.app_scope);
                view.switch_scope(false, window, cx);
                assert!(!view.app_scope);
                assert!(!view.draft.global);
                view.setup_command
                    .update(cx, |input, cx| input.set_value("npm ci", window, cx));
                view.commit_setup(cx);
                view.run_command
                    .update(cx, |input, cx| input.set_value("npm run dev", window, cx));
                view.commit_run(cx);
                view.setup_timeout
                    .update(cx, |input, cx| input.set_value("120", window, cx));
                view.commit_number("worktree-setup-timeout", window, cx);
                view.draft.worktree_dir = Some("/fixture/worktrees".into());
                view.commit("worktree-folder", cx);
            });
        })
        .unwrap();
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            settings
                .read(cx)
                .baseline
                .as_ref()
                .unwrap()
                .worktree_dir
                .as_deref()
                == Some("/fixture/worktrees")
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "workspace edits did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    server.join().unwrap();
    let paths: Vec<_> = writes
        .lock()
        .unwrap()
        .iter()
        .map(|patch| patch["path"].clone())
        .collect();
    assert_eq!(
        paths,
        [
            json!(["worktree_setup"]),
            json!(["workspaces", "run"]),
            json!(["worktree_setup_timeout"]),
            json!(["worktree_dir"])
        ]
    );
}
