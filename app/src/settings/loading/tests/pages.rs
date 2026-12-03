use super::*;

#[gpui_kit::test]
fn archive_limit_uses_the_project_numeric_control_and_saves_on_blur(cx: &mut TestAppContext) {
    use super::super::super::InputEvent;
    use serde_json::json;
    let mut document = json!({
        "archive":{"limit_mb":1024},
        "_layers":{
            "global":{}, "project":{}, "global_effective":{},
            "global_path":"/home/config.json", "project_path":"/repo/config.json", "errors":[]
        }
    });
    let (endpoint, server) = server_with_body(6, move |route, body| {
        if body.is_empty() {
            return if route == "/api/config/scopes" {
                ("200 OK", document.to_string())
            } else {
                response(route)
            };
        }
        assert_eq!(route, "/api/config/scopes");
        let patch: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(patch["scope"], "project");
        assert_eq!(patch["patches"].as_array().unwrap().len(), 1);
        assert_eq!(patch["patches"][0]["path"], json!(["archive", "limit_mb"]));
        assert_eq!(patch["patches"][0]["value"], 64);
        document["archive"]["limit_mb"] = json!(64);
        document["_layers"]["project"]["archive"] = json!({"limit_mb":64});
        ("200 OK", document.to_string())
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                assert_eq!(view.draft.archive.limit_mb, 1024);
                view.archive_limit.update(cx, |input, cx| {
                    input.set_value("64", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            });
        })
        .unwrap();
    wait_for_instructions(cx, &settings, |view, _| {
        view.baseline.as_ref().unwrap().archive.limit_mb == 64
    });
    cx.read(|cx| assert!(settings.read(cx).row_error("archive-limit").is_none()));
    server.join().unwrap();
}

#[gpui_kit::test]
fn review_instructions_save_each_layer_on_blur_and_keep_text_after_errors(cx: &mut TestAppContext) {
    use super::super::super::InputEvent;
    use serde_json::json;
    for global in [false, true] {
        let patches = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = patches.clone();
        let mut document = json!({
            "review":{"instructions":"Project rules"},
            "_layers":{
                "global":{"review":{"instructions":"Global rules"}},
                "project":{"review":{"instructions":"Project rules"}},
                "global_effective":{"review":{"instructions":"Global rules"}},
                "global_path":"/home/config.json","project_path":"/repo/config.json","errors":[]
            }
        });
        let (endpoint, server) = server_with_body(8, move |route, body| {
            if body.is_empty() {
                return if route == "/api/config/scopes" {
                    ("200 OK", document.to_string())
                } else {
                    response(route)
                };
            }
            assert_eq!(route, "/api/config/scopes");
            let body: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(body["scope"], if global { "global" } else { "project" });
            assert_eq!(body["patches"].as_array().unwrap().len(), 1);
            assert_eq!(
                body["patches"][0]["path"],
                json!(["review", "instructions"])
            );
            let value = body["patches"][0]["value"].clone();
            received.lock().unwrap().push(value.clone());
            if value == "Rejected rules" {
                return (
                    "400 Bad Request",
                    json!({"error":"Review instructions could not be saved."}).to_string(),
                );
            }
            document["review"]["instructions"] = value.clone();
            document["_global"] = json!(global);
            document["_layers"][if global { "global" } else { "project" }]["review"]["instructions"] =
                value.clone();
            if global {
                document["_layers"]["global_effective"]["review"]["instructions"] = value;
            }
            ("200 OK", document.to_string())
        });
        let (window, settings) = unpainted_settings(cx, endpoint.clone());
        wait_settled(cx, &settings);
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    let config = view.draft.scoped(global);
                    view.app_scope = global;
                    view.install(config.clone(), window, cx);
                    view.writer.seed(&endpoint, config);
                    assert_eq!(
                        view.review_instructions.read(cx).value().as_str(),
                        if global {
                            "Global rules"
                        } else {
                            "Project rules"
                        }
                    );
                    view.review_instructions
                        .update(cx, |_, cx| cx.emit(InputEvent::Blur));
                });
            })
            .unwrap();
        cx.run_until_parked();
        assert!(patches.lock().unwrap().is_empty());
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    view.review_instructions.update(cx, |input, cx| {
                        input.set_value("x".repeat(4_001), window, cx);
                        cx.emit(InputEvent::Blur);
                    });
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(
                settings
                    .read(cx)
                    .row_error("review-instructions")
                    .unwrap()
                    .contains("4,000")
            );
        });
        assert!(patches.lock().unwrap().is_empty());
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    view.review_instructions.update(cx, |input, cx| {
                        input.set_value(" \nSaved rules\n  Keep examples.\n", window, cx);
                        cx.emit(InputEvent::Blur);
                    });
                });
            })
            .unwrap();
        wait_for_instructions(cx, &settings, |view, _| {
            view.baseline.as_ref().unwrap().local_review_instructions()
                == Some("Saved rules\n  Keep examples.")
        });
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    assert!(view.row_error("review-instructions").is_none());
                    view.review_instructions.update(cx, |input, cx| {
                        input.set_value("Rejected rules", window, cx);
                        cx.emit(InputEvent::Blur);
                    });
                });
            })
            .unwrap();
        wait_for_instructions(cx, &settings, |view, _| {
            view.row_error("review-instructions").is_some()
        });
        cx.read(|cx| {
            let view = settings.read(cx);
            assert_eq!(
                view.review_instructions.read(cx).value().as_str(),
                "Rejected rules"
            );
            let error = view.row_error("review-instructions").unwrap();
            assert!(error.contains("could not be saved"), "{error}");
            assert_eq!(
                view.baseline.as_ref().unwrap().local_review_instructions(),
                Some("Saved rules\n  Keep examples.")
            );
        });
        window
            .update(cx, |host, window, cx| {
                host.settings.update(cx, |view, cx| {
                    view.review_instructions.update(cx, |input, cx| {
                        input.set_value(" \n\t", window, cx);
                        cx.emit(InputEvent::Blur);
                    });
                });
            })
            .unwrap();
        wait_for_instructions(cx, &settings, |view, _| {
            view.baseline
                .as_ref()
                .unwrap()
                .local_review_instructions()
                .is_none()
        });
        assert_eq!(
            *patches.lock().unwrap(),
            vec![
                json!("Saved rules\n  Keep examples."),
                json!("Rejected rules"),
                json!(null)
            ]
        );
        server.join().unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
}

fn wait_for_instructions(
    cx: &mut TestAppContext,
    settings: &Entity<Settings>,
    ready: impl Fn(&Settings, &gpui_kit::App) -> bool,
) {
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| ready(settings.read(cx), cx)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "review instructions save did not settle"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn review_rounds_unchanged_blur_does_not_write_and_enter_applies_live(cx: &mut TestAppContext) {
    use super::super::super::InputEvent;
    let (endpoint, server) = server_with_body(6, |route, body| {
        if !body.is_empty() {
            let config: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(config["review"]["auto_fix_rounds"], 3);
            return ("200 OK", body.to_owned());
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.review_fix_rounds
                    .update(cx, |_, cx| cx.emit(InputEvent::Blur));
                view.review_fix_rounds.update(cx, |input, cx| {
                    input.set_value("3", window, cx);
                    cx.emit(InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    });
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
                .review
                .auto_fix_rounds
                == 3
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    server.join().unwrap();
}

#[gpui_kit::test]
fn workspace_setup_commits_text_and_clamps_zero_seconds(cx: &mut TestAppContext) {
    use super::super::super::InputEvent;
    let configs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = configs.clone();
    let (endpoint, server) = server(8, move |route| {
        if matches!(route, "/api/config/scopes" | "/api/config") {
            let index = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return (
                "200 OK",
                serde_json::json!({
                    "worktree_setup": if index == 0 { None } else { Some("printf ready") },
                    "worktree_setup_timeout": if index < 2 { 600 } else if index == 2 { 1 } else { 120 }
                })
                .to_string(),
            );
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.select_launch_page("workspaces", cx);
                assert!(!view.app_scope);
                view.setup_command.update(cx, |input, cx| {
                    input.set_value("printf ready", window, cx);
                    cx.emit(InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    });
                });
                view.setup_timeout.update(cx, |input, cx| {
                    input.set_value("0", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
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
                .worktree_setup
                .as_deref()
                == Some("printf ready")
                && settings
                    .read(cx)
                    .baseline
                    .as_ref()
                    .unwrap()
                    .worktree_setup_timeout
                    == 1
                && configs.load(std::sync::atomic::Ordering::SeqCst) >= 3
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.read(|cx| {
        let view = settings.read(cx);
        assert!(view.row_error("worktree-setup-timeout").is_none());
        assert_eq!(view.baseline.as_ref().unwrap().worktree_setup_timeout, 1);
    });
    assert_eq!(configs.load(std::sync::atomic::Ordering::SeqCst), 3);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.setup_timeout.update(cx, |input, cx| {
                    input.set_value("120", window, cx);
                    cx.emit(InputEvent::Blur);
                });
            })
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
                .worktree_setup_timeout
                == 120
                && configs.load(std::sync::atomic::Ordering::SeqCst) >= 4
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.read(|cx| {
        assert!(
            settings
                .read(cx)
                .row_error("worktree-setup-timeout")
                .is_none()
        )
    });
    assert_eq!(configs.load(std::sync::atomic::Ordering::SeqCst), 4);
    server.join().unwrap();
}

#[gpui_kit::test]
fn profiles_open_subpages_and_commit_fields_without_an_apply_button(cx: &mut TestAppContext) {
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let configs = reads.clone();
    let (endpoint, server) = server(6, move |route| {
        if matches!(route, "/api/config/scopes" | "/api/config") {
            let read = configs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return ("200 OK", serde_json::json!({"profiles":{"codex":{"agent":"codex", "approval":"ask", "about": if read == 0 { "before" } else { "after" }}}}).to_string());
        }
        if route == "/api/profiles" {
            return ("200 OK", r#"[{"name":"codex:native","source":"codex","agent":"codex","approval":"ask","about":"Native recipe","config_path":"/fixture/.codex/config.toml"}]"#.into());
        }
        response(route)
    });
    let (window, settings) = unpainted_settings(cx, endpoint);
    wait_settled(cx, &settings);
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                view.edit(Some("codex".into()), window, cx);
                assert!(view.editor.is_some());
                assert!(view.native_detail.is_none());
                let editor = view.editor.clone().unwrap();
                editor.update(cx, |editor, cx| {
                    editor.name.update(cx, |input, cx| {
                        input.set_value("  codex  ", window, cx);
                        cx.emit(super::super::super::InputEvent::Blur);
                    });
                    editor.about.update(cx, |input, cx| {
                        input.set_value("after", window, cx);
                        cx.emit(super::super::super::InputEvent::Blur);
                    });
                });
            })
        })
        .unwrap();
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| {
            settings.read(cx).baseline.as_ref().unwrap().profiles["codex"].about == "after"
        }) {
            break;
        }
        if Instant::now() >= deadline {
            cx.read(|cx| {
                let view = settings.read(cx);
                panic!("profile blur never wrote: requests={}, draft={:?}, desired={:?}, error={:?}, editor={:?}",
                    reads.load(std::sync::atomic::Ordering::SeqCst), view.draft.profiles,
                    view.writer.desired(&view.endpoint), view.row_error("profile:codex:about"),
                    view.editor.as_ref().map(|editor| (editor.read(cx).old.clone(), editor.read(cx).name_error.clone(), editor.read(cx).original.clone())));
            });
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    window
        .update(cx, |host, window, cx| {
            host.settings.update(cx, |view, cx| {
                assert!(
                    view.editor.is_some(),
                    "live saving must keep the subpage open"
                );
                assert_eq!(
                    view.editor
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .name
                        .read(cx)
                        .value()
                        .as_str(),
                    "codex"
                );
                view.edit(Some("codex:native".into()), window, cx);
                assert!(view.editor.is_none());
                assert!(!view.native_detail.as_ref().unwrap().editable());
                assert_eq!(
                    view.native_detail.as_ref().unwrap().config_location(),
                    "/fixture/.codex/config.toml"
                );
            })
        })
        .unwrap();
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
    server.join().unwrap();
}
