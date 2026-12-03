use crate::daemon::Endpoint;
use gpui_kit::{AnyWindowHandle, App, BorrowAppContext as _, Global, Window, WindowId};
use std::{collections::HashMap, time::Instant};

#[derive(Default)]
pub struct Views {
    selected: HashMap<WindowId, (Endpoint, String)>,
    last_typed: Option<Instant>,
}
impl Global for Views {}

#[derive(Clone, Default)]
pub struct Activity {
    pub in_view: Option<String>,
    pub selected: Option<(Endpoint, String)>,
    pub foreground: bool,
    pub last_typed: Option<Instant>,
}

pub fn init(cx: &mut App) {
    if cx.has_global::<Views>() {
        return;
    }
    cx.set_global(Views::default());
    cx.intercept_keystrokes(|event, window, cx| {
        if window.is_window_active()
            && !event.keystroke.modifiers.platform
            && event
                .context_stack
                .iter()
                .any(|context| context.contains("Terminal"))
        {
            cx.update_global::<Views, _>(|views, _| views.last_typed = Some(Instant::now()));
        }
    })
    .detach();
    cx.on_window_closed(|cx, id| {
        cx.update_global::<Views, _>(|views, _| {
            views.selected.remove(&id);
        });
    })
    .detach();
}

pub fn selected(window: AnyWindowHandle, endpoint: &Endpoint, workspace: &str, cx: &mut App) {
    init(cx);
    let selection = (endpoint.clone(), workspace.to_owned());
    if cx.global::<Views>().selected.get(&window.window_id()) != Some(&selection) {
        cx.update_global::<Views, _>(|views, _| {
            views.selected.insert(window.window_id(), selection);
        });
    }
}

pub fn current(endpoint: &Endpoint, borrowed_window: Option<&Window>, cx: &mut App) -> Activity {
    let active = cx.windows().into_iter().find(|handle| {
        if let Some(window) = borrowed_window.filter(|window| window.window_handle() == *handle) {
            window.is_window_active()
        } else {
            handle
                .update(cx, |_, window, _| window.is_window_active())
                .unwrap_or(false)
        }
    });
    let views = cx.try_global::<Views>();
    let selected = active.and_then(|window| views?.selected.get(&window.window_id()).cloned());
    Activity {
        in_view: selected
            .as_ref()
            .filter(|(project, _)| project == endpoint)
            .map(|(_, workspace)| workspace.clone()),
        selected,
        foreground: active.is_some(),
        last_typed: views.and_then(|views| views.last_typed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{test::TestWindowExt as _, *};

    struct Host {
        focus: FocusHandle,
        context: &'static str,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .track_focus(&self.focus)
                .key_context(self.context)
                .capture_key_down(|_, _, cx| cx.stop_propagation())
        }
    }

    #[gpui_kit::test]
    fn foreground_selection_is_project_scoped_and_only_terminal_keys_record_typing(
        cx: &mut TestAppContext,
    ) {
        let a = Endpoint::parse("http://127.0.0.1:9").unwrap();
        let b = Endpoint::parse("http://127.0.0.1:10").unwrap();
        cx.update(gpui_kit::init);
        let terminal = cx.open_window(size(px(400.), px(300.)), |window, cx| {
            super::init(cx);
            selected(window.window_handle(), &a, "t1", cx);
            let host = cx.new(|cx| Host {
                focus: cx.focus_handle(),
                context: "Terminal",
            });
            host.read(cx).focus.clone().focus(window, cx);
            window.activate_window();
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(current(&a, None, cx).in_view.as_deref(), Some("t1"));
            assert!(current(&b, None, cx).in_view.is_none());
            assert!(current(&a, None, cx).last_typed.is_none());
        });
        cx.update_window(terminal.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("a", cx);
        })
        .unwrap();
        let typed = cx.update(|cx| current(&a, None, cx).last_typed.unwrap());
        let settings = cx.open_window(size(px(400.), px(300.)), |window, cx| {
            let host = cx.new(|cx| Host {
                focus: cx.focus_handle(),
                context: "Input",
            });
            host.read(cx).focus.clone().focus(window, cx);
            window.activate_window();
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.run_until_parked();
        cx.update_window(settings.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("b", cx);
            let activity = current(&a, Some(window), cx);
            assert!(activity.foreground);
            assert!(activity.in_view.is_none());
            assert_eq!(activity.last_typed, Some(typed));
        })
        .unwrap();
        VisualTestContext::from_window(settings.into(), cx).deactivate_window();
        cx.update(|cx| {
            let activity = current(&a, None, cx);
            assert!(!activity.foreground);
            assert!(activity.in_view.is_none());
        });
    }
}
