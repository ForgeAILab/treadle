use super::*;
use crate::memory_model::{Change, Note, Write as MemoryWrite};
use crate::settings::pages::Page;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{BorrowAppContext as _, px, size};

fn wait_for(
    cx: &mut TestAppContext,
    settings: &Entity<Settings>,
    ready: impl Fn(&Settings, &gpui_kit::App) -> bool,
) {
    let deadline = crate::test_wait::deadline();
    loop {
        cx.run_until_parked();
        if cx.read(|cx| ready(settings.read(cx), cx)) {
            break;
        }
        assert!(Instant::now() < deadline, "memory operation did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn note_actions_write_from_settings_and_back_keeps_search(cx: &mut TestAppContext) {
    let mut note = Note {
        id: "mfixture".into(),
        title: "Daemon writer".into(),
        body: "Keep one writer".into(),
        kind: "convention".into(),
        area: "general".into(),
        scope: "project".into(),
        author: "user".into(),
        status: "active".into(),
        created: 1,
        updated: 1,
    };
    let (endpoint, server) = server_with_body(10, move |route, body| {
        if route == "/api/memory?scope=all" {
            return (
                "200 OK",
                serde_json::to_string(&vec![note.clone()]).unwrap(),
            );
        }
        if route == "/api/memory" {
            let write: MemoryWrite = serde_json::from_str(body).unwrap();
            match write.change {
                Change::Edit {
                    title,
                    expected_updated,
                    ..
                } => {
                    assert_eq!(expected_updated, Some(note.updated));
                    note.title = title.unwrap();
                }
                Change::Retire {
                    expected_updated, ..
                } => {
                    assert_eq!(expected_updated, Some(note.updated));
                    note.status = "retired".into();
                }
                Change::Promote { to, .. } => assert_eq!(to, "AGENTS.md"),
                Change::Add {
                    title, user, kind, ..
                } => {
                    assert!(user);
                    assert_eq!(kind, "preference");
                    note.id = "uadded".into();
                    note.title = title;
                    note.scope = "user".into();
                    note.kind = kind;
                    note.status = "active".into();
                }
            }
            note.updated += 1;
            return ("200 OK", serde_json::to_string(&note).unwrap());
        }
        response(route)
    });
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
        cx.update_global::<crate::workbench::Workbench, _>(|state, _| {
            state.project_name = Some("Fixture".into())
        });
    });
    let mut settings = None;
    let window = cx.open_window(size(px(1000.), px(750.)), |window, cx| {
        let view = cx.new(|cx| Settings::new(endpoint, window, cx));
        settings = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let settings = settings.unwrap();
    wait_settled(cx, &settings);
    settings.update(cx, |view, cx| view.select_page(Page::Memory, cx));
    wait_for(cx, &settings, |view, cx| {
        !view.memory.read(cx).notes.is_empty()
    });
    cx.update_window(window.into(), |_, window, cx| {
        let memory = settings.read(cx).memory.clone();
        memory.update(cx, |memory, cx| {
            memory
                .query
                .update(cx, |input, cx| input.set_value("Daemon", window, cx))
        });
        window.render_frame(cx);
        window.click("memory-note-mfixture", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("memory-breadcrumb").visible());
        window.click("memory-edit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes(window.into(), "cmd-a");
    cx.simulate_input(window.into(), "Daemon updated");
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-save", cx);
    })
    .unwrap();
    wait_for(cx, &settings, |view, cx| {
        view.memory.read(cx).notes[0].title == "Daemon updated"
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-promote", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.simulate_input(window.into(), "AGENTS.md");
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-create-request", cx);
    })
    .unwrap();
    wait_for(cx, &settings, |view, cx| {
        view.memory.read(cx).notes[0].updated == 3
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-retire", cx);
    })
    .unwrap();
    wait_for(cx, &settings, |view, cx| {
        view.memory.read(cx).notes[0].status == "retired"
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-breadcrumb", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let view = settings.read(cx);
        assert_eq!(
            view.memory.read(cx).query.read(cx).value().as_str(),
            "Daemon"
        );
        assert!(window.try_find("memory-note-mfixture").is_none());
        window.click("settings-all-projects", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-add", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-save", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("memory-note-error").visible());
        let editor = settings.read(cx).memory_editor.clone().unwrap();
        editor.update(cx, |editor, cx| editor.focus_title(window, cx));
    })
    .unwrap();
    cx.simulate_input(window.into(), "Use compact lists");
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("memory-save", cx);
    })
    .unwrap();
    wait_for(cx, &settings, |view, cx| {
        view.memory
            .read(cx)
            .notes
            .iter()
            .any(|note| note.id == "uadded")
    });
    server.join().unwrap();
}
