use super::*;
use gpui_cn::terminal::{FixtureSource, TerminalConfig, TerminalInput};
use gpui_kit::base::Root;
use gpui_kit::{
    Context, InputEvent, IntoElement, Modifiers, MouseButton, Render, Role, ScrollDelta,
    TestAppContext, WindowHandle, point,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use std::sync::Mutex;

struct Harness(Session, &'static str);
impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(640.))
            .h(px(320.))
            .relative()
            .child(self.0.element(self.1.into(), None, cx))
    }
}

struct Setup {
    window: WindowHandle<Root>,
    resets: Rc<Cell<usize>>,
    inputs: Arc<Mutex<Vec<TerminalInput>>>,
    terminal: Entity<TerminalState>,
    menu: Entity<MenuState>,
}

fn setup(cx: &mut TestAppContext, mouse: bool) -> Setup {
    setup_for(cx, mouse, "fixture-terminal")
}

fn setup_for(cx: &mut TestAppContext, mouse: bool, id: &'static str) -> Setup {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
    });
    let source = FixtureSource::new(if mouse {
        "\x1b[?1049h\x1b[?1003h\x1b[?1006h\x1b[?1007lfixture"
    } else {
        "fixture"
    });
    let inputs = source.inputs();
    let resets = Rc::new(Cell::new(0));
    let callback = resets.clone();
    let state_slot = Rc::new(std::cell::RefCell::new(None));
    let state_result = state_slot.clone();
    let window = cx.open_window(size(px(640.), px(320.)), move |window, cx| {
        let (source, input) = crate::terminal_input::with_input(source);
        let terminal =
            cx.new(|cx| TerminalState::new(source, TerminalConfig::default(), window, cx));
        let stream = crate::daemon::TerminalStream {
            resize: std::sync::mpsc::channel().0,
            output: Arc::new(AtomicBool::new(true)),
            live_output: Arc::new(AtomicBool::new(true)),
        };
        let session = Session::new(terminal.clone(), stream, false, input, cx, move |_, _| {
            callback.set(callback.get() + 1)
        });
        state_slot.replace(Some((terminal.clone(), session.menu.clone())));
        let harness = cx.new(|cx| {
            cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
            cx.observe(&session.menu, |_, _, cx| cx.notify()).detach();
            Harness(session, id)
        });
        Root::new(harness, window, cx)
    });
    cx.update_window(window.into(), |_, window, _| window.activate_window())
        .unwrap();
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    let (terminal, menu) = state_result.borrow_mut().take().unwrap();
    Setup {
        window,
        resets,
        inputs,
        terminal,
        menu,
    }
}

fn assert_terminal_context_menu(cx: &mut TestAppContext, id: &'static str) {
    for mouse_reporting in [false, true] {
        let setup = setup_for(cx, mouse_reporting, id);
        setup.inputs.lock().unwrap().clear();
        cx.update_window(setup.window.into(), |_, window, cx| {
            window.hover(id, cx);
            window.right_click(id, cx);
            window.render_frame(cx);
            if mouse_reporting {
                assert!(!setup.menu.read(cx).is_open());
                assert!(window.find_all_by_role(Role::Menu).is_empty());
                assert!(setup.inputs.lock().unwrap().iter().any(|input| matches!(input,
                    TerminalInput::Mouse(mouse) if mouse.action == gpui_cn::terminal::input::MouseAction::Press
                        && mouse.button == Some(gpui_cn::terminal::input::MouseButton::Right))));
                let position = window.find(id).bounds().center();
                let modifiers = Modifiers { shift: true, ..Default::default() };
                window.dispatch_event(gpui_kit::MouseDownEvent {
                    position, button: MouseButton::Right, modifiers, ..Default::default()
                }.to_platform_input(), cx);
                window.dispatch_event(gpui_kit::MouseUpEvent {
                    position, button: MouseButton::Right, modifiers, ..Default::default()
                }.to_platform_input(), cx);
                window.render_frame(cx);
            }
            assert!(setup.menu.read(cx).is_open());
            assert_eq!(window.find_all_by_role(Role::Menu).len(), 1, "{id}, mouse reporting {mouse_reporting}");
            assert_eq!(window.find_all_by_role(Role::MenuItem)[0].label(), Some("Copy"));
            let presses = setup.inputs.lock().unwrap().iter().filter(|input| matches!(input,
                TerminalInput::Mouse(mouse) if mouse.action == gpui_cn::terminal::input::MouseAction::Press
                    && mouse.button == Some(gpui_cn::terminal::input::MouseButton::Right))).count();
            assert_eq!(presses, usize::from(mouse_reporting));
            window.press("escape", cx);
            window.render_frame(cx);
            assert!(!setup.menu.read(cx).is_open());
            assert!(window.find_all_by_role(Role::Menu).is_empty());
        }).unwrap();
    }
}

#[gpui_kit::test]
fn context_menu_agent_terminal_has_one_panel_with_mouse_reporting_off_and_on(
    cx: &mut TestAppContext,
) {
    assert_terminal_context_menu(cx, "terminal-agent");
}

#[gpui_kit::test]
fn context_menu_shell_terminal_has_one_panel_with_mouse_reporting_off_and_on(
    cx: &mut TestAppContext,
) {
    assert_terminal_context_menu(cx, "terminal-shell");
}

#[gpui_kit::test]
fn reset_menu_stays_reachable_while_the_program_tracks_the_pointer(cx: &mut TestAppContext) {
    let setup = setup(cx, true);
    setup.inputs.lock().unwrap().clear();
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.hover("fixture-terminal", cx);
        window.right_click("fixture-terminal", cx);
        assert!(!setup.menu.read(cx).is_open());
        assert!(setup.inputs.lock().unwrap().iter().any(|input| matches!(input,
            TerminalInput::Mouse(mouse) if mouse.action == gpui_cn::terminal::input::MouseAction::Press
                && mouse.button == Some(gpui_cn::terminal::input::MouseButton::Right))));
        let position = window.find("fixture-terminal").bounds().center();
        window.dispatch_event(gpui_kit::MouseDownEvent {
            position, button: MouseButton::Right,
            modifiers: Modifiers { shift: true, ..Default::default() },
            ..Default::default()
        }.to_platform_input(), cx);
        window.dispatch_event(gpui_kit::MouseUpEvent {
            position, button: MouseButton::Right,
            modifiers: Modifiers { shift: true, ..Default::default() },
            ..Default::default()
        }.to_platform_input(), cx);
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(setup.resets.get(), 1);
}

#[gpui_kit::test]
fn shift_wheel_reaches_tracking_programs_without_alternate_scroll(cx: &mut TestAppContext) {
    let setup = setup(cx, true);
    setup.inputs.lock().unwrap().clear();
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.hover("fixture-terminal", cx);
        let position = window.find("fixture-terminal").bounds().center();
        window.dispatch_event(
            ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., 1.)),
                modifiers: Modifiers {
                    shift: true,
                    ..Default::default()
                },
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    let inputs = setup.inputs.lock().unwrap();
    let modes = setup
        .terminal
        .read_with(cx, |terminal, _| terminal.frame().modes);
    assert!(!modes.alternate_scroll);
    let wheels: Vec<_> = inputs
        .iter()
        .filter_map(|input| match input {
            TerminalInput::Mouse(mouse)
                if matches!(
                    mouse.action,
                    gpui_cn::terminal::input::MouseAction::ScrollUp
                        | gpui_cn::terminal::input::MouseAction::ScrollDown
                ) =>
            {
                Some(mouse)
            }
            _ => None,
        })
        .collect();
    assert_eq!(wheels.len(), 3);
    assert!(wheels.iter().all(|mouse| mouse.modifiers.shift));
    assert!(!inputs.iter().any(|input| matches!(
        input,
        TerminalInput::Key(_) | TerminalInput::Text(_) | TerminalInput::Scroll(_)
    )));
}

#[gpui_kit::test]
fn terminals_have_no_mouse_mode_hint(cx: &mut TestAppContext) {
    for mouse in [false, true] {
        let setup = setup(cx, mouse);
        cx.update_window(setup.window.into(), |_, window, cx| {
            window.hover("fixture-terminal", cx);
            assert!(window.try_find("terminal-mouse-hint").is_none());
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn wheel_without_shift_still_reaches_a_mouse_tracking_program(cx: &mut TestAppContext) {
    let setup = setup(cx, true);
    setup.inputs.lock().unwrap().clear();
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.scroll("fixture-terminal", ScrollDelta::Lines(point(0., 1.)), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(setup.inputs.lock().unwrap().iter().filter(|input| matches!(input,
        TerminalInput::Mouse(mouse) if matches!(mouse.action,
            gpui_cn::terminal::input::MouseAction::ScrollUp | gpui_cn::terminal::input::MouseAction::ScrollDown))).count(), 3);
}

#[gpui_kit::test]
fn precision_wheel_accumulates_rows_and_discards_the_old_direction(cx: &mut TestAppContext) {
    let setup = setup(cx, true);
    setup.inputs.lock().unwrap().clear();
    cx.update_window(setup.window.into(), |_, window, cx| {
        let state = setup.terminal.read(cx);
        let (cell, _) = state
            .appearance()
            .clone()
            .with_font_size(state.font_size(cx))
            .measure(window, cx);
        for fraction in [0.4, 0.4, 0.4, -0.4, -0.7] {
            window.scroll(
                "fixture-terminal",
                ScrollDelta::Pixels(point(px(0.), cell.height * fraction)),
                cx,
            );
        }
    })
    .unwrap();
    cx.run_until_parked();
    let wheels: Vec<_> = setup
        .inputs
        .lock()
        .unwrap()
        .iter()
        .filter_map(|input| match input {
            TerminalInput::Mouse(mouse)
                if matches!(
                    mouse.action,
                    gpui_cn::terminal::input::MouseAction::ScrollUp
                        | gpui_cn::terminal::input::MouseAction::ScrollDown
                ) =>
            {
                Some(mouse.action)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        wheels,
        [
            gpui_cn::terminal::input::MouseAction::ScrollUp,
            gpui_cn::terminal::input::MouseAction::ScrollDown,
        ]
    );
}

#[gpui_kit::test]
fn a_primary_screen_wheel_notch_scrolls_three_rows_locally(cx: &mut TestAppContext) {
    let setup = setup(cx, false);
    setup.inputs.lock().unwrap().clear();
    cx.update_window(setup.window.into(), |_, window, cx| {
        window.scroll("fixture-terminal", ScrollDelta::Lines(point(0., 1.)), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        *setup.inputs.lock().unwrap(),
        [TerminalInput::Scroll(
            gpui_cn::terminal::input::ScrollRequest::Lines(-3)
        )]
    );
}
