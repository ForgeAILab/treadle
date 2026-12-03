use super::*;
use core::prelude::v1::test;
#[test]
fn remote_search_is_app_only_and_adjacent_to_projects() {
    assert_eq!(&Page::ALL[..2], &[Page::Projects, Page::Remote]);
    for query in ["remote", "iphone", "tailscale", "https"] {
        assert!(
            search::rows()
                .iter()
                .any(|entry| entry.page == Page::Remote && entry.score(query).is_some())
        );
    }
}
#[test]
fn page_kinds_define_scope_availability() {
    for page in [
        Page::Skills,
        Page::Permissions,
        Page::Delivery,
        Page::Terminal,
        Page::Projects,
        Page::Remote,
    ] {
        assert!(page.visible_in(true));
        assert!(!page.visible_in(false));
        assert_eq!(page.kind(), PageKind::AppOnly);
    }
    for page in [
        Page::Profiles,
        Page::Memory,
        Page::Review,
        Page::Merge,
        Page::Monitor,
        Page::Safety,
        Page::Notifications,
        Page::Workspaces,
    ] {
        assert!(page.visible_in(false));
        assert!(page.visible_in(true));
        assert_eq!(page.kind(), PageKind::Overridable);
    }
    for page in [Page::Settled] {
        assert_eq!(page.kind(), PageKind::ProjectOnly);
        assert!(!page.visible_in(true));
        assert!(page.visible_in(false));
    }
    for page in Page::ALL {
        assert!(page.config_global(true));
        assert_eq!(page.config_global(false), page.kind() == PageKind::AppOnly);
    }
    for row in search::rows() {
        assert!(row.page.visible_in(row.page.app_wide()));
        if row.id.starts_with("notify-") {
            assert!(!row.page.app_wide());
        }
        if row.id.ends_with("-skills") || row.id == "test-notifications" {
            assert!(row.page.app_wide());
        }
    }
}
#[test]
fn collapsed_pages_remove_only_their_section_destinations() {
    let open = navigation_entries(&BTreeSet::new());
    let closed = navigation_entries(&BTreeSet::from([Page::Monitor]));
    assert_eq!(open.len() - closed.len(), Page::Monitor.sections().len());
    assert!(closed.contains(&(Page::Monitor, None)));
    assert!(!closed.contains(&(Page::Monitor, Some("ACTIVITY"))));
    assert!(closed.contains(&(Page::Review, Some("WORKFLOW"))));
    for page in Page::ALL {
        assert_eq!(
            open.iter().filter(|(p, _)| *p == page).count(),
            page.sections().len() + 1
        );
    }
}
#[test]
fn loading_and_error_statuses_share_the_page_titles_content_edges() {
    let mut header = page_header(Page::Review);
    let mut status = page_status();
    assert_eq!(status.style().padding.left, header.style().padding.left);
    assert_eq!(status.style().padding.right, header.style().padding.right);
    assert_eq!(
        status.style().padding.left,
        Some(px(SETTINGS_CONTENT_PADDING).into())
    );
}

#[test]
fn settings_pages_cover_only_the_supported_groups_and_embed_their_icons() {
    let labels = Page::ALL.map(Page::label);
    assert_eq!(
        labels,
        [
            "Projects",
            "Remote access",
            "Notifications",
            "Delivery",
            "Terminal",
            "Permissions",
            "Agent skills",
            "Profiles",
            "Memory",
            "Review",
            "Monitor",
            "Safety",
            "Workspaces",
            "Merge",
            "Settled tasks",
        ]
    );
    assert_eq!(
        PAGE_GROUPS
            .iter()
            .flat_map(|(_, pages)| pages.iter().copied())
            .collect::<Vec<_>>(),
        Page::ALL,
    );
    assert_eq!(
        PAGE_GROUPS
            .iter()
            .map(|(group, _)| *group)
            .collect::<Vec<_>>(),
        ["GENERAL", "AGENTS", "WORKSPACES"]
    );
    assert_eq!(
        PAGE_GROUPS[0]
            .1
            .iter()
            .copied()
            .filter(|page| page.visible_in(true))
            .collect::<Vec<_>>(),
        [
            Page::Projects,
            Page::Remote,
            Page::Notifications,
            Page::Delivery,
            Page::Terminal,
            Page::Permissions,
            Page::Skills
        ]
    );
    assert_eq!(
        Page::ALL
            .into_iter()
            .filter(|page| page.visible_in(false))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            Page::Profiles,
            Page::Memory,
            Page::Review,
            Page::Monitor,
            Page::Safety,
            Page::Notifications,
            Page::Workspaces,
            Page::Merge,
            Page::Settled
        ])
    );
    for page in Page::ALL {
        assert!(
            gpui_kit::assets::AllAssets
                .load(&page.icon().path())
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn settings_copy_has_no_special_planning_role() {
    for row in super::search::rows() {
        assert!(
            !format!("{} {}", row.title, row.description)
                .to_lowercase()
                .contains("orchestrator")
        );
    }
    for source in [
        include_str!("mod.rs"),
        include_str!("profiles.rs"),
        include_str!("review.rs"),
        include_str!("monitor.rs"),
        include_str!("workspaces.rs"),
        include_str!("notifications.rs"),
        include_str!("projects.rs"),
        include_str!("permissions.rs"),
        include_str!("skills.rs"),
        include_str!("safety.rs"),
        include_str!("delivery.rs"),
        include_str!("render.rs"),
    ] {
        for line in source.split("#[cfg(test)]").next().unwrap().lines() {
            if line.contains('"') {
                assert!(!line.to_lowercase().contains("orchestrator"), "{line}");
            }
        }
    }
}

fn assert_plain_copy(text: &str) {
    assert!(!text.contains('_'), "Config key in Settings copy: {text}");
    assert!(!text.contains("workspaces.run"), "{text}");
    for redundant in [
        "Global profiles are reusable in every project",
        "Choose how finished work gets reviewed",
        "Choose which task events send desktop notifications",
        "Appearance and behavior for terminals in every project",
        "Edit advanced settings in config.json",
        "Delivery diagnostics are written to stderr",
    ] {
        assert!(!text.contains(redundant), "{text}");
    }
}

#[test]
fn indexed_titles_and_descriptions_keep_config_keys_in_search_only() {
    for row in search::rows() {
        assert_plain_copy(&row.title);
        assert_plain_copy(&row.description);
    }
}

#[gpui_kit::test]
fn broken_screen_recording_shows_recovery_message_and_both_actions(cx: &mut TestAppContext) {
    use crate::permissions::{Grants, ScreenRecordingState};
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::parse("http://127.0.0.1:1").unwrap();
    cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
        cx.set_global(Grants {
            screen_recording: false,
            screen_recording_state: ScreenRecordingState::NotWorking,
            accessibility: true,
        });
    });
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = Settings::new(endpoint, window, cx);
            view.load_generation += 1;
            view.load_state = ConfigLoad::Idle;
            let config = Config::default();
            view.baseline = Some(config.clone());
            view.install(config, window, cx);
            view.select_page(Page::Permissions, cx);
            view
        });
        gpui_kit::base::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find_by_label("Screen Recording: Not working").is_some());
        assert!(window.try_find_by_label("Screen Recording: Granted").is_none());
        assert!(window.try_find_by_label("Allowed in System Settings, but captures fail. Turn Treadle off and on in Screen & System Audio Recording, then reopen Treadle").is_some());
        assert!(window.try_find("screen-recording-system-settings").is_some());
        assert!(window.try_find("screen-recording-reopen").is_some());
    }).unwrap();
}

#[gpui_kit::test]
fn override_tags_render_only_in_project_scope_without_project_links(cx: &mut TestAppContext) {
    use crate::workbench::{Connection, ProjectContext};
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::parse("http://127.0.0.1:1").unwrap();
    let other = Endpoint::parse("http://127.0.0.1:2").unwrap();
    cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
        crate::workbench::projects(
            vec![
                ProjectContext {
                    name: "treadle".into(),
                    endpoint: endpoint.clone(),
                    connection: Connection::Connected,
                },
                ProjectContext {
                    name: "foo".into(),
                    endpoint: other.clone(),
                    connection: Connection::Connected,
                },
            ],
            cx,
        );
    });
    let config: Config = serde_json::from_value(serde_json::json!({
        "_layers": {
            "global": {}, "global_effective": {},
            "project": {"max_workers":6,"review":{"enabled":false,"auto_fix":false,"auto_fix_rounds":3},"notify":{"done":false}},
            "global_path":"/fixture/global.json", "project_path":"/fixture/project.json", "errors":[]
        }
    })).unwrap();
    let mut settings = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = Settings::new(endpoint.clone(), window, cx);
            view.load_generation += 1;
            view.load_state = ConfigLoad::Idle;
            view.project_available = true;
            view.project_name = "treadle".into();
            view.baseline = Some(config.clone());
            view.install(config.scoped(false), window, cx);
            view
        });
        settings = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let settings = settings.unwrap();
    for (page, row) in [
        (Page::Review, "review-enabled"),
        (Page::Review, "review-auto-fix"),
        (Page::Review, "review-auto-fix-rounds"),
        (Page::Monitor, "max-workers"),
        (Page::Notifications, "notify-done"),
    ] {
        for global in [false, true] {
            cx.update_window(window.into(), |_, window, cx| {
                settings.update(cx, |view, cx| {
                    view.app_scope = global;
                    view.select_page(page, cx);
                    view.install(config.scoped(global), window, cx);
                });
                window.render_frame(cx);
                assert!(
                    window
                        .within(SharedString::from(format!("setting-row-{row}")))
                        .find("row-label")
                        .visible()
                );
                if global {
                    assert!(window.try_find("setting-source").is_none());
                    assert!(
                        window
                            .try_find(SharedString::from(format!("reset-{row}")))
                            .is_none()
                    );
                } else {
                    assert!(
                        window
                            .within(SharedString::from(format!("setting-row-{row}")))
                            .find_by_label("Overridden here")
                            .visible()
                    );
                    assert!(
                        window
                            .find(SharedString::from(format!("reset-{row}")))
                            .visible()
                    );
                }
                assert!(
                    window
                        .try_find(SharedString::from(format!("overridden-in-{row}")))
                        .is_none()
                );
                assert!(window.try_find_by_label("Open treadle settings").is_none());
                assert!(window.try_find_by_label("Open foo settings").is_none());
                if page == Page::Notifications {
                    assert!(window.try_find("test-notification").is_none());
                    assert!(window.try_find("reset-notify-waiting").is_none());
                }
            })
            .unwrap();
        }
    }
    cx.update_window(window.into(), |_, window, cx| {
        settings.update(cx, |view, cx| view.select_page(Page::Delivery, cx));
        window.render_frame(cx);
        assert!(window.find("test-notification").visible());
        assert!(window.try_find("notify-done").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn rendered_page_notes_and_descriptions_use_plain_copy(cx: &mut TestAppContext) {
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::parse("http://127.0.0.1:1").unwrap();
    cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
    });
    let mut settings = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = Settings::new(endpoint, window, cx);
            view.load_generation += 1;
            view.project_available = true;
            view.project_name = "Fixture".into();
            view.project_root = Some("/fixture/project".into());
            view.terminal_fonts_loaded = true;
            view.skills_busy = false;
            view.load_state = ConfigLoad::Idle;
            let config: Config = serde_json::from_value(serde_json::json!({
                "future_key": true,
                "orchestrator": "missing-profile",
                "root_role": "missing-role",
                "profiles": {"local": {"agent":"codex"}}
            })).unwrap();
            view.baseline = Some(config.clone());
            view.install(config, window, cx);
            view.native = serde_json::from_value(serde_json::json!([
                {"name":"codex:native", "source":"codex", "agent":"codex", "approval":"ask", "about":"Native profile"}
            ])).unwrap();
            view
        });
        settings = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let settings = settings.unwrap();
    cx.update_window(window.into(), |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    for global in [false, true] {
        for page in Page::ALL.into_iter().filter(|page| page.visible_in(global)) {
            cx.update_window(window.into(), |_, window, cx| {
                settings.update(cx, |view, cx| {
                    view.app_scope = global;
                    view.select_page(page, cx);
                });
                window.render_frame(cx);
                if page == Page::Projects {
                    assert_eq!(window.find_all("edit-config-json").len(), 0);
                    assert!(window.find("open-global-config").visible());
                    assert!(window.try_find("section-CONFIGURATION FILE").is_none());
                }
                assert!(window.try_find("settings-intro").is_none());
                assert!(window.try_find_by_label("Root agent").is_none());
                assert!(window.try_find("treadle-profiles-note").is_none());
                let labels = window.find_all_by_role(AccessibleRole::Label);
                if !matches!(page, Page::Permissions | Page::Skills | Page::Settled) {
                    assert!(!labels.is_empty(), "{page:?} rendered no labels");
                }
                for note in labels {
                    if let Some(text) = note.label() {
                        assert_plain_copy(text);
                    }
                }
            })
            .unwrap();
        }
    }
    for query in ["future_key", "orchestrator", "root_role"] {
        cx.update_window(window.into(), |_, window, cx| {
            settings.update(cx, |view, cx| {
                view.app_scope = false;
                view.select_page(Page::Projects, cx);
                view.query = query.into();
                view.search_changed(window, cx);
            });
            window.render_frame(cx);
            assert!(window.find_by_label("Advanced settings").visible());
            assert!(window.try_find_by_label("Root agent").is_none());
            for row in window.find_all_by_role(AccessibleRole::Label) {
                assert_plain_copy(row.label().unwrap());
            }
        })
        .unwrap();
    }
    let endpoint = Endpoint::unix(format!("/tmp/{}daemon.sock", "long-folder/".repeat(30)));
    cx.update_window(window.into(), |_, window, cx| {
        settings.update(cx, |view, cx| {
            view.query.clear();
            view.endpoint = endpoint.clone();
            view.select_page(Page::Projects, cx);
        });
        window.render_frame(cx);
        let label = window.find("server-row");
        let value = window.find("server-row-detail");
        assert_eq!(value.label(), Some(endpoint.url().as_str()));
        assert!(value.bounds().size.width < label.bounds().size.width);
        assert!(
            value.bounds().origin.x + value.bounds().size.width <= window.viewport_size().width
        );
    })
    .unwrap();
}
