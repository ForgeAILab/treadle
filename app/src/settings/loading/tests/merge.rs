use super::*;
use crate::settings::{Config, InputEvent, Layers, SelectEvent};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn document(global: &Value, project: &Value, global_scope: bool) -> String {
    let mut defaults = serde_json::to_value(Config::default()).unwrap();
    for (key, value) in global["merge"].as_object().unwrap() {
        defaults["merge"][key] = value.clone();
    }
    if let Some(checks) = global.get("checks") {
        defaults["checks"] = checks.clone();
    }
    let global_effective = defaults.clone();
    for (key, value) in project["merge"].as_object().unwrap() {
        defaults["merge"][key] = value.clone();
    }
    if let Some(checks) = project.get("checks") {
        defaults["checks"] = checks.clone();
    }
    let project_effective = defaults.clone();
    let mut config: Config = serde_json::from_value(if global_scope {
        global_effective.clone()
    } else {
        defaults
    })
    .unwrap();
    config.global = global_scope;
    config.layers = Some(Layers {
        global: global.clone(),
        project: project.clone(),
        global_effective,
        project_effective: Some(project_effective),
        global_path: "/fixture/global.json".into(),
        project_path: "/fixture/project/.treadle/config.json".into(),
        errors: vec![],
        issues: vec![],
    });
    serde_json::to_string(&config).unwrap()
}

fn wait_saved(
    cx: &mut TestAppContext,
    settings: &Entity<Settings>,
    predicate: impl Fn(&Config) -> bool,
) {
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| settings.read(cx).baseline.as_ref().is_some_and(&predicate)) {
            return;
        }
        assert!(Instant::now() < deadline, "merge setting was not saved");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn merge_settings_write_both_scopes_and_reject_invalid_check_rows(cx: &mut TestAppContext) {
    let writes = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = writes.clone();
    let mut global = json!({"merge":{"auto":"off"}});
    let mut project = json!({"merge":{"check":[{"paths":["src/**"],"run":"true"}]}});
    let (endpoint, server) = server_with_body(12, move |route, body| {
        if route == "/api/config/scopes" {
            let mut global_scope = false;
            if !body.is_empty() {
                let request: Value = serde_json::from_str(body).unwrap();
                global_scope = request["scope"] == "global";
                let target = if global_scope {
                    &mut global
                } else {
                    &mut project
                };
                for patch in request["patches"].as_array().unwrap() {
                    let path = patch["path"].as_array().unwrap();
                    let group = path[0].as_str().unwrap();
                    let key = path[1].as_str().unwrap();
                    if patch["remove"] == true {
                        target[group].as_object_mut().unwrap().remove(key);
                    } else {
                        target[group][key] = patch["value"].clone();
                    }
                }
                captured.lock().unwrap().push(request);
            }
            return ("200 OK", document(&global, &project, global_scope));
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.select_launch_page("merge", cx);
                view.switch_scope(true, window, cx);
                assert!(
                    view.search_entries()
                        .iter()
                        .all(|entry| entry.page != crate::settings::pages::Page::Merge
                            || matches!(entry.id.as_str(), "merge-auto" | "checks-max-parallel"))
                );
                view.merge_auto.update(cx, |select, cx| {
                    select.set_selected(["land".to_string()], cx);
                    cx.emit(SelectEvent::Changed(vec!["land".to_string()]));
                });
            })
        })
        .unwrap();
    wait_saved(cx, &settings, |config| config.merge.auto == "land");
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.switch_scope(false, window, cx);
                view.merge_auto.update(cx, |select, cx| {
                    select.set_selected(["land_and_settle".to_string()], cx);
                    cx.emit(SelectEvent::Changed(vec!["land_and_settle".to_string()]));
                });
            })
        })
        .unwrap();
    wait_saved(cx, &settings, |config| {
        config.merge.auto == "land_and_settle"
    });
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                let editor = &view.merge_checks[0];
                editor
                    .paths
                    .update(cx, |input, cx| input.set_value("[", window, cx));
                editor.command.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let view = settings.read(cx);
        assert!(
            view.row_errors
                .contains_key(&format!("merge-check-{}", view.merge_checks[0].key))
        );
    });
    assert_eq!(writes.lock().unwrap().len(), 2);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                let editor = &view.merge_checks[0];
                editor.paths.update(cx, |input, cx| {
                    input.set_value("src/**\ntests/**", window, cx)
                });
                editor.command.update(cx, |input, cx| {
                    input.set_value(" ", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let view = settings.read(cx);
        assert_eq!(
            view.row_errors[&format!("merge-check-{}", view.merge_checks[0].key)],
            "Enter a check command"
        );
    });
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.merge_checks[0].command.update(cx, |input, cx| {
                    input.set_value("cargo test --offline", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    wait_saved(cx, &settings, |config| {
        config.merge.entries()[0].run == "cargo test --offline"
    });
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.merge_check_timeout.update(cx, |input, cx| {
                    input.set_value("0", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(
            settings
                .read(cx)
                .row_errors
                .contains_key("merge-check-timeout")
        )
    });
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.merge_check_timeout.update(cx, |input, cx| {
                    input.set_value("120", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    wait_saved(cx, &settings, |config| config.merge.check_timeout == 120);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.merge_resolve_timeout.update(cx, |input, cx| {
                    input.set_value("0", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    wait_saved(cx, &settings, |config| config.merge.resolve_timeout == 0);
    settings.update(cx, |view, _| {
        view.writer.operation(
            &view.endpoint,
            false,
            "merge-auto",
            Some(vec!["merge".into(), "auto".into()]),
            None,
            None,
        )
    });
    wait_saved(cx, &settings, |config| config.merge.auto == "land");
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.check_slots.update(cx, |input, cx| {
                    input.set_value("0", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            });
        })
        .unwrap();
    wait_saved(cx, &settings, |config| config.checks.max_parallel == 1);
    server.join().unwrap();
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 7);
    assert_eq!(writes[0]["scope"], "global");
    assert_eq!(writes[1]["scope"], "project");
    assert!(
        writes[2]["patches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|patch| patch["value"][0]["paths"] == json!(["src/**", "tests/**"]))
    );
    assert_eq!(writes[5]["patches"][0]["remove"], true);
    assert_eq!(
        writes[6]["patches"][0]["path"],
        json!(["checks", "max_parallel"])
    );
}

#[gpui_kit::test]
fn merge_check_save_keeps_an_entry_focused_command(cx: &mut TestAppContext) {
    let writes = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = writes.clone();
    let global = json!({"merge":{"auto":"off"}});
    let mut project = json!({"merge":{"check":[
        {"paths":["src/**"],"run":"cargo test","focused":"cargo test -p core"}
    ]}});
    let (endpoint, server) = server_with_body(6, move |route, body| {
        if route == "/api/config/scopes" {
            if !body.is_empty() {
                let request: Value = serde_json::from_str(body).unwrap();
                for patch in request["patches"].as_array().unwrap() {
                    let path = patch["path"].as_array().unwrap();
                    project[path[0].as_str().unwrap()][path[1].as_str().unwrap()] =
                        patch["value"].clone();
                }
                captured.lock().unwrap().push(request);
            }
            return ("200 OK", document(&global, &project, false));
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.select_launch_page("merge", cx);
                view.switch_scope(false, window, cx);
                view.merge_checks[0].command.update(cx, |input, cx| {
                    input.set_value("cargo test --offline", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
        })
        .unwrap();
    wait_saved(cx, &settings, |config| {
        config.merge.entries()[0].run == "cargo test --offline"
    });
    server.join().unwrap();
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    let saved = writes[0]["patches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|patch| patch["path"] == json!(["merge", "check"]))
        .unwrap();
    assert_eq!(
        saved["value"],
        json!([{"paths":["src/**"],"run":"cargo test --offline","focused":"cargo test -p core"}])
    );
    cx.read(|cx| {
        let entries = settings.read(cx).baseline.as_ref().unwrap().merge.entries();
        assert_eq!(entries[0].extra["focused"], "cargo test -p core");
    });
}
