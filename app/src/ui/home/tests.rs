use super::*;
use core::prelude::v1::test;
use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt as _};

pub(super) fn fixture(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Attach>) {
    fixture_at(cx, 1440.)
}

fn fixture_at(cx: &mut TestAppContext, width: f32) -> (WindowHandle<Root>, Entity<Attach>) {
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        workbench::init(endpoint.clone(), cx);
    });
    let slot = Rc::new(RefCell::new(None));
    let result = slot.clone();
    let window = cx.open_window(size(px(width), px(920.)), move |window, cx| {
        let attach = cx.new(|cx| {
            let mut view = Attach {
                attention_notice: None,
                permissions: cx.new(|cx| crate::permissions::Setup::new(window, cx)),
                fixture: None,
                init_dialog: None,
                init_generation: 0,
                quit_count: None,
                quit_dont_ask: false,
                quit_focus: cx.focus_handle(),
                projects: Vec::new(),
                selected: None,
                home: Home::default(),
                next_id: 0,
                storage: None,
                saved: Saved::default(),
                error: None,
                empty_projects_open: true,
                sessions: cx.new(crate::monitor::Sessions::new),
                scroll: PanelScroll::default(),
                tooltips: Rc::default(),
                focus: cx.focus_handle(),
                switcher: None,
                server_list: Default::default(),
                _clicks: None,
                _server_projects: None,
            };
            for (index, since) in [30, 10, 20].into_iter().enumerate() {
                let id = view.create_entry(
                    Some(format!("/fixture/project-{index}").into()),
                    false,
                    endpoint.clone(),
                    window,
                    cx,
                );
                let entry = view.projects.iter_mut().find(|e| e.id == id).unwrap();
                entry.loading = false;
                entry.view.update(cx, |project, _| {
                    let task = TaskInfo {
                        id: "need".into(),
                        title: format!("Question {index}"),
                        need_id: Some("question".into()),
                        need_since: Some(since),
                        workspace_status: WorkspaceStatus::new("waiting"),
                        ..Default::default()
                    };
                    let mut state = super::super::super::test_support::state(vec![], vec![task]);
                    state.repo = format!("/fixture/project-{index}");
                    project.state = Some(state);
                });
            }
            view
        });
        slot.replace(Some(attach.clone()));
        Root::new(attach, window, cx)
    });
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
    let attach = result.borrow_mut().take().unwrap();
    (window, attach)
}

#[gpui_kit::test]
fn cards_reflow_to_one_column_in_a_narrow_mac_window(cx: &mut TestAppContext) {
    let (window, _) = fixture_at(cx, 720.);
    cx.update_window(window.into(), |_, window, _| {
        let first = window.find("home-card-0").bounds();
        let second = window.find("home-card-1").bounds();
        let third = window.find("home-card-2").bounds();
        assert_eq!(first.origin.x, second.origin.x);
        assert_eq!(second.origin.x, third.origin.x);
        assert!(first.bottom() <= second.top());
        assert!(second.bottom() <= third.top());
        assert!(first.right() <= px(720.));
        assert!(window.find("home-all").bounds().right() <= px(720.));
    })
    .unwrap();
}

#[gpui_kit::test]
fn home_defaults_to_all_and_orders_cross_project_needs_by_age(cx: &mut TestAppContext) {
    let (window, attach) = fixture(cx);
    attach.read_with(cx, |view, cx| {
        assert_eq!(view.selected, None);
        assert!(view.projects.iter().all(|e| !e.view.read(cx).presented));
    });
    cx.update_window(window.into(), |_, window, cx| {
        assert!(
            window.find("home-need-1-need").bounds().origin.y
                < window.find("home-need-2-need").bounds().origin.y
        );
        assert!(
            window.find("home-need-2-need").bounds().origin.y
                < window.find("home-need-0-need").bounds().origin.y
        );
        window.click("home-card-1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    attach.read_with(cx, |view, _| {
        assert_eq!(view.selected, None);
        assert_eq!(view.home.scope, Some(1));
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("home-workspace-1-need").bounds().size.width > px(0.));
        window.click("home-need-1-need", cx);
    })
    .unwrap();
    cx.run_until_parked();
    attach.read_with(cx, |view, cx| {
        assert_eq!(view.selected, Some(1));
        assert_eq!(view.active().unwrap().read(cx).selected, "need");
    });
    attach.update(cx, |view, _| view.projects[0].select_when_ready = true);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("home", cx);
    })
    .unwrap();
    cx.run_until_parked();
    attach.read_with(cx, |view, cx| {
        assert_eq!(view.selected, None);
        assert_eq!(view.home.scope, None);
        assert!(view.projects.iter().all(|entry| !entry.select_when_ready));
        assert!(view.projects.iter().all(|e| !e.view.read(cx).presented));
    });
}

#[gpui_kit::test]
fn focused_project_opens_normally_and_home_keeps_the_open_project_action(cx: &mut TestAppContext) {
    let (window, attach) = fixture(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("home-card-2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("home-open-focused-project", cx);
    })
    .unwrap();
    cx.run_until_parked();
    attach.read_with(cx, |view, _| assert_eq!(view.selected, Some(2)));
    attach.update(cx, |view, cx| {
        view.projects.clear();
        view.selected = None;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("home-open-project").label(),
            Some("Open project…")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn home_owns_default_and_workspaces_without_becoming_a_project_choice(cx: &mut TestAppContext) {
    let (window, attach) = fixture(cx);
    cx.update_window(window.into(), |_, window, cx| {
        attach.update(cx, |view, cx| {
            let path = crate::folder_project::scratch_path().unwrap();
            let id = view.create_entry(
                Some(path.clone()),
                true,
                Endpoint::parse("http://127.0.0.1:9").unwrap(),
                window,
                cx,
            );
            let entry = view
                .projects
                .iter_mut()
                .find(|entry| entry.id == id)
                .unwrap();
            entry.loading = false;
            entry.view.update(cx, |project, _| {
                let task = TaskInfo {
                    id: "draft".into(),
                    title: "Draft".into(),
                    workspace_status: WorkspaceStatus::new("idle"),
                    ..Default::default()
                };
                let mut state = super::super::super::test_support::state(vec![], vec![task]);
                state.repo = path.display().to_string();
                state.git = false;
                project.state = Some(state);
                project.regroup_workspaces();
            });
            view.sync_settings_projects(cx);
            assert_eq!(cx.global::<workbench::Workbench>().projects.len(), 3);
            assert_eq!(
                view.projects.iter().filter(|entry| entry.is_home()).count(),
                1
            );
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("home-new-workspace").bounds().size.width > px(0.));
        assert!(
            window
                .within("home-project-3")
                .find("workspace-root")
                .bounds()
                .size
                .width
                > px(0.)
        );
        assert_eq!(window.find_all("home-workspace-3-root").len(), 1);
        let mut page = window.within("home-scroll");
        assert!(page.find("home-workspace-3-root").bounds().size.width > px(0.));
        assert!(page.find("home-workspace-3-draft").bounds().size.width > px(0.));
        page.click("home-workspace-3-root", cx);
    })
    .unwrap();
    cx.run_until_parked();
    attach.read_with(cx, |view, cx| {
        assert_eq!(view.selected, Some(3));
        let project = view.active().unwrap();
        assert_eq!(project.read(cx).selected, "root");
        assert!(!project.read(cx).state.as_ref().unwrap().git);
    });
    cx.update_window(window.into(), |_, window, cx| {
        attach.update(cx, |view, cx| view.close_project(3, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    attach.read_with(cx, |view, _| {
        assert_eq!(view.selected, None);
        assert!(view.projects.iter().any(Entry::is_home));
    });
}

#[gpui_kit::test]
fn home_error_sits_at_the_row_end_and_a_failed_attach_waits_for_nothing(cx: &mut TestAppContext) {
    let (window, attach) = fixture(cx);
    let mut project = None;
    cx.update_window(window.into(), |_, window, cx| {
        attach.update(cx, |view, cx| {
            let path = crate::folder_project::scratch_path().unwrap();
            let id = view.create_entry(
                Some(path),
                true,
                Endpoint::parse("http://127.0.0.1:9").unwrap(),
                window,
                cx,
            );
            let entry = view
                .projects
                .iter_mut()
                .find(|entry| entry.id == id)
                .unwrap();
            entry.loading = false;
            entry.error = Some("Home's folder is a file".into());
            entry.view.update(cx, |view, _| {
                view.daemon_update.failed = true;
                view.daemon_update.restarting = false;
            });
            project = Some(entry.view.clone());
            cx.notify();
        });
    })
    .unwrap();
    let project = project.unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let error = window.find("home-error");
        assert_eq!(error.label(), Some("Error: Home's folder is a file"));
        let error = error.bounds();
        let add = window.find("home-new-workspace").bounds();
        let row = window.find("home").bounds();
        // Home ……… ⚠ +
        assert!(error.right() <= add.left());
        assert!(add.left() - error.right() <= px(SPACE_1 + 0.5));
        assert!(
            error.left() > row.center().x,
            "{error:?} at the end of {row:?}"
        );
        assert!(
            window.try_find("sidebar-loading").is_none(),
            "nothing retries a failed attach"
        );
    })
    .unwrap();
    project.update(cx, |view, cx| {
        view.daemon_update.restarting = true;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("sidebar-loading").is_some(),
            "a retry shows the loading skeleton"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_project_before_state_shows_loading_bars_not_a_made_up_name(cx: &mut TestAppContext) {
    let (window, attach) = fixture(cx);
    let mut project = None;
    cx.update_window(window.into(), |_, window, cx| {
        attach.update(cx, |view, cx| {
            // A project attached by address knows neither its name nor its folder.
            let id = view.create_entry(
                None,
                false,
                Endpoint::parse("http://127.0.0.1:9").unwrap(),
                window,
                cx,
            );
            assert_eq!(id, 3);
            project = Some(view.projects.last().unwrap().view.clone());
            cx.notify();
        });
    })
    .unwrap();
    let project = project.unwrap();
    let loading = |window: &mut Window, id: &str| {
        let group = window.find(id.to_owned());
        assert_eq!(group.role(), Some(Role::Status));
        assert_eq!(group.label(), Some("Loading"));
    };
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let tab = window.find("home-scope-3");
        assert_eq!(tab.label(), Some("Project, loading"));
        assert!(
            window
                .within("home-scope-3")
                .try_find("project-name-loading")
                .is_some()
        );
        assert_eq!(
            window.find("home-card-3").label(),
            Some("Focus project, loading")
        );
        let card = window.within("home-card-3");
        assert!(card.try_find("home-card-name-loading").is_some());
        assert!(card.try_find("home-card-path-loading").is_some());
        assert!(
            window.try_find("home-path-3").is_none(),
            "no raw socket URL"
        );
        loading(window, "home-card-loading");
        window.click("home-card-3", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        loading(window, "home-workspaces-loading-3");
    })
    .unwrap();
    // A stopped server before state: nothing is loading.
    project.update(cx, |view, cx| {
        view.connection = workbench::Connection::Stopped;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("home-workspaces-loading-3").is_none());
        assert!(window.try_find("home-card-loading").is_none());
    })
    .unwrap();
    project.update(cx, |view, cx| {
        view.connection = workbench::Connection::Connected;
        let mut state = super::super::super::test_support::state(vec![], vec![]);
        state.repo = "/fixture/project-3".into();
        view.state = Some(state);
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("home-scope-3").label(), Some("project-3"));
        for id in [
            "project-name-loading",
            "home-card-name-loading",
            "home-card-path-loading",
            "home-card-loading",
            "home-workspaces-loading-3",
        ] {
            assert!(window.try_find(id).is_none(), "{id} left over");
        }
    })
    .unwrap();
}
