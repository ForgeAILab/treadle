use super::*;
use gpui_cn::terminal::{FixtureSource, TerminalConfig, TerminalInput};
use gpui_kit::base::Root;
use gpui_kit::{Context, Render, TestAppContext, point, test::TestWindowExt as _};
use std::{cell::RefCell, sync::Mutex};

struct Harness(Session);

impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.element("copy-terminal".into(), None, cx))
    }
}

#[gpui_kit::test]
fn frozen_selection_keyboard_and_context_copy_never_send_input(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        cx.bind_keys(crate::menu_bar::bindings());
    });
    for (status, paused, saved_screen) in [
        ("hibernated", true, Some(true)),
        ("hibernated", false, Some(true)),
        ("exited", false, Some(true)),
        ("hibernated", false, Some(false)),
    ] {
        let task = crate::daemon::TaskInfo {
            id: "copy".into(),
            status: status.into(),
            paused,
            saved_screen,
            session: Some(crate::daemon::AgentSession {
                agent: "claude".into(),
                id: "session".into(),
            }),
            ..Default::default()
        };
        let text = if saved_screen == Some(false) {
            "No saved screen. Type to resume."
        } else {
            "copy this screen"
        };
        let source = FixtureSource::new(text);
        let inputs: Arc<Mutex<Vec<TerminalInput>>> = source.inputs();
        let slot = Rc::new(RefCell::new(None));
        let result = slot.clone();
        let window = cx.open_window(size(px(640.), px(320.)), move |window, cx| {
            let (source, wheel_input) = crate::terminal_input::with_input(source);
            let terminal =
                cx.new(|cx| TerminalState::new(source, TerminalConfig::default(), window, cx));
            let input = cx.new(|_| {
                WakeInput::new(
                    crate::daemon::Endpoint::parse("http://127.0.0.1:9").unwrap(),
                    "copy".into(),
                )
            });
            let mut session = Session::new(
                terminal.clone(),
                crate::daemon::TerminalStream {
                    resize: std::sync::mpsc::channel().0,
                    output: Arc::new(AtomicBool::new(true)),
                    live_output: Arc::new(AtomicBool::new(true)),
                },
                status == "hibernated" && !paused,
                wheel_input,
                cx,
                |_, _| {},
            );
            session.wake_input = Some(input.clone());
            session.sync_input(&task, cx);
            let harness = cx.new(|cx| {
                cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
                cx.observe(&session.menu, |_, _, cx| cx.notify()).detach();
                Harness(session)
            });
            slot.replace(Some((harness.clone(), terminal, input)));
            Root::new(harness, window, cx)
        });
        let (harness, terminal, input) = result.borrow_mut().take().unwrap();
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        inputs.lock().unwrap().clear();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("before drag".into()));
        cx.update_window(window.into(), |_, window, cx| {
            let state = terminal.read(cx);
            let bounds = window.find("copy-terminal").bounds();
            let (cell, padding) = state
                .appearance()
                .clone()
                .with_font_size(state.font_size(cx))
                .measure(window, cx);
            let origin = Geometry::new(bounds, cell, padding, true)
                .cell_bounds(0, 0)
                .origin
                + point(cell.width * 0.1, cell.height / 2.);
            window.drag(
                origin,
                origin + point(cell.width * text.len() as f32, px(0.)),
                cx,
            );
            assert!(
                terminal.read(cx).has_selection(),
                "{status}, paused={paused}"
            );
            window.press("cmd-c", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(text)
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.press("cmd-a", cx);
            window.press("cmd-c", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap()
                .starts_with(text)
        );

        cx.update_window(window.into(), |_, window, cx| {
            terminal.update(cx, |terminal, cx| { terminal.clear_selection(cx); });
            let reset = harness.read(cx).0.reset.clone();
            let entries = terminal_context_items(&terminal, reset, cx);
            assert!(matches!(&entries[0], MenuEntry::Item(item) if item.label().as_ref() == "Copy" && item.is_disabled()));
            assert!(matches!(&entries[1], MenuEntry::Item(item) if item.label().as_ref() == "Select All" && !item.is_disabled()));
            window.right_click("copy-terminal", cx);
            window.press("down", cx);
            window.press("enter", cx);
        }).unwrap();
        cx.run_until_parked();
        assert!(terminal.read_with(cx, |terminal, _| terminal.has_selection()));
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "before menu copy".into(),
        ));
        cx.update_window(window.into(), |_, window, cx| {
            window.right_click("copy-terminal", cx);
            window.press("down", cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap()
                .starts_with(text)
        );
        input.read_with(cx, |input, _| {
            assert!(!input.queue.waking && !input.queue.sending);
            assert!(input.queue.pending.is_empty() && input.queue.bytes == 0);
        });
        assert!(
            inputs.lock().unwrap().is_empty(),
            "{status}, paused={paused}"
        );
    }
}
