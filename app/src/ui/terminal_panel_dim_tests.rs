use super::*;
use core::prelude::v1::test;
use gpui_cn::terminal::{FixtureSource, TerminalConfig, TerminalInput};
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Host(Entity<Project>);
impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |view, cx| {
            let pane = view.panes.pane(view.panes.focused).unwrap().clone();
            view.terminal_pane(&pane, size(px(640.), px(300.)), cx)
        })
    }
}

struct Fixture {
    window: WindowHandle<Root>,
    project: Entity<Project>,
    terminal: Entity<TerminalState>,
    inputs: Arc<Mutex<Vec<TerminalInput>>>,
    live: Arc<AtomicBool>,
}

fn fixture(cx: &mut TestAppContext, status: &str, paused: bool, shell: bool) -> Fixture {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        crate::workbench::init(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
        cx.bind_keys(crate::menu_bar::bindings());
    });
    let task = TaskInfo {
        id: "agent".into(),
        title: "Agent".into(),
        agent: Some("claude".into()),
        status: status.into(),
        paused,
        has_terminal: true,
        saved_screen: Some(true),
        session: Some(daemon::AgentSession {
            agent: "claude".into(),
            id: "session".into(),
        }),
        ..Default::default()
    };
    let source = FixtureSource::new("copy this screen");
    let inputs = source.inputs();
    let live = Arc::new(AtomicBool::new(status != "hibernated"));
    let stream_live = live.clone();
    let snapshot = status == "hibernated" && !paused;
    let slot = Rc::new(RefCell::new(None));
    let result = slot.clone();
    let project_slot = Rc::new(RefCell::new(None));
    let project_result = project_slot.clone();
    let window = cx.open_window(size(px(640.), px(332.)), move |window, cx| {
        let project = cx.new(|cx| {
            let mut view = Project::new(
                Endpoint::parse("http://127.0.0.1:9").unwrap(),
                None,
                None,
                window,
                cx,
            );
            view.state = Some(super::super::test_support::state(
                vec![],
                vec![task.clone()],
            ));
            view.selected = task.id.clone();
            let tabs = view.tabs.entry(task.id.clone()).or_default();
            let id = if shell {
                tabs.add_shell(&daemon::ShellInfo {
                    id: "agent.1".into(),
                    task: task.id.clone(),
                    ..Default::default()
                });
                "agent.1"
            } else {
                tabs.sync_agents(&[&task]);
                "agent"
            };
            view.panes.show(crate::panes::Tab {
                workspace: task.id.clone(),
                id: id.into(),
            });
            let (source, input) = crate::terminal_input::with_input(source);
            let terminal =
                cx.new(|cx| TerminalState::new(source, TerminalConfig::default(), window, cx));
            cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
            let mut session = Session::new(
                terminal.clone(),
                daemon::TerminalStream {
                    resize: std::sync::mpsc::channel().0,
                    output: Arc::new(AtomicBool::new(true)),
                    live_output: stream_live,
                },
                snapshot,
                input,
                cx,
                |_, _| {},
            );
            if !shell {
                session.wake_input = Some(cx.new(|_| {
                    crate::terminal_pane::WakeInput::new(
                        Endpoint::parse("http://127.0.0.1:9").unwrap(),
                        task.id.clone(),
                    )
                }));
                session.sync_input(&task, cx);
            }
            view.terminals.insert(id.into(), session);
            slot.replace(Some(terminal));
            view
        });
        let terminal = slot.borrow_mut().take().unwrap();
        let host = cx.new(|cx| {
            cx.observe(&project, |_, _, cx| cx.notify()).detach();
            Host(project.clone())
        });
        slot.replace(Some(terminal));
        project_slot.replace(Some(project));
        Root::new(host, window, cx)
    });
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    let project = project_result.borrow_mut().take().unwrap();
    Fixture {
        window,
        project,
        terminal: result.borrow_mut().take().unwrap(),
        inputs,
        live,
    }
}

fn scrims(window: &Window, cx: &App) -> Vec<gpui_kit::Quad> {
    let mut color = gpui_cn::Theme::global(cx).tokens().scrim;
    color.a *= 0.9;
    window
        .painted_quads()
        .into_iter()
        .filter(|quad| {
            quad.background.as_solid().is_some_and(|paint| {
                paint.h == color.h
                    && paint.s == color.s
                    && paint.l == color.l
                    && paint.a > 0.
                    && paint.a <= color.a
            })
        })
        .collect()
}

#[gpui_kit::test]
fn scrim_states_and_banner_layering(cx: &mut TestAppContext) {
    for (status, paused, shell, dimmed) in [
        ("hibernated", true, false, true),
        ("hibernated", false, false, true),
        ("exited", false, false, true),
        ("working", false, false, false),
        ("waiting", false, false, false),
        ("hibernated", false, true, false),
        ("exited", false, true, false),
    ] {
        let fixture = fixture(cx, status, paused, shell);
        cx.update_window(fixture.window.into(), |_, window, cx| {
            let quads = scrims(window, cx);
            assert_eq!(
                quads.len(),
                usize::from(dimmed),
                "{status}, paused={paused}, shell={shell}"
            );
            if status == "hibernated" && !shell {
                let banner = window.find("agent-status-1").bounds();
                let wake = window.find("wake-workspace").bounds();
                assert!(
                    quads[0].bounds.top().0 >= f32::from(banner.bottom()) * window.scale_factor()
                );
                assert!(wake.bottom() <= banner.bottom());
                assert_eq!(
                    window.find("wake-workspace").label(),
                    Some("Wake hibernated workspace")
                );
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn waking_stays_dim_until_live_output_and_rerenders_keep_the_fade(cx: &mut TestAppContext) {
    let fixture = fixture(cx, "hibernated", false, false);
    fixture.project.update(cx, |view, cx| {
        let task = &mut view.state.as_mut().unwrap().tasks[0];
        task.status = "starting".into();
        view.terminals["agent"].sync_input(task, cx);
        cx.notify();
    });
    cx.update_window(fixture.window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(scrims(window, cx).len(), 1);
        assert!(window.try_find("agent-status-1").is_some());
    })
    .unwrap();
    fixture.live.store(true, Ordering::Release);
    cx.update_window(fixture.window.into(), |_, window, cx| {
        window.render_frame(cx)
    })
    .unwrap();
    cx.background_executor
        .advance_clock(Duration::from_millis(75));
    cx.update_window(fixture.window.into(), |_, window, cx| {
        window.render_frame(cx);
        let alpha = scrims(window, cx)[0].background.as_solid().unwrap().a;
        assert!((alpha - 0.225).abs() < 0.001);
        window.render_frame(cx);
        assert_eq!(
            scrims(window, cx)[0].background.as_solid().unwrap().a,
            alpha
        );
    })
    .unwrap();
    cx.background_executor
        .advance_clock(Duration::from_millis(75));
    cx.update_window(fixture.window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(scrims(window, cx).is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn dimmed_content_keeps_selection_copy_scroll_and_context_menu(cx: &mut TestAppContext) {
    let fixture = fixture(cx, "hibernated", false, false);
    fixture.inputs.lock().unwrap().clear();
    cx.update_window(fixture.window.into(), |_, window, cx| {
        assert_eq!(scrims(window, cx).len(), 1);
        let state = fixture.terminal.read(cx);
        let bounds = window.find("terminal-agent").bounds();
        let (cell, padding) = state
            .appearance()
            .clone()
            .with_font_size(state.font_size(cx))
            .measure(window, cx);
        let origin = gpui_cn::terminal::Geometry::new(bounds, cell, padding, true)
            .cell_bounds(0, 0)
            .origin
            + point(cell.width * 0.1, cell.height / 2.);
        window.drag(origin, origin + point(cell.width * 16., px(0.)), cx);
        assert!(fixture.terminal.read(cx).has_selection());
        window.press("cmd-c", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("copy this screen")
    );
    cx.update_window(fixture.window.into(), |_, window, cx| {
        window.press("cmd-a", cx);
        window.right_click("terminal-agent", cx);
        assert!(
            fixture.project.read(cx).terminals["agent"]
                .menu
                .read(cx)
                .is_open()
        );
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap()
            .starts_with("copy this screen")
    );
    cx.update_window(fixture.window.into(), |_, window, cx| {
        window.scroll("terminal-agent", ScrollDelta::Lines(point(0., 1.)), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        *fixture.inputs.lock().unwrap(),
        vec![TerminalInput::Scroll(
            gpui_cn::terminal::input::ScrollRequest::Lines(-3)
        )]
    );
    assert!(!fixture.project.read_with(cx, |view, cx| {
        view.terminals["agent"]
            .wake_input
            .as_ref()
            .unwrap()
            .read(cx)
            .waking()
    }));
}
