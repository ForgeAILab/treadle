//! The inline error mark: a red ⚠ right after the name of what failed, with
//! the error as its tooltip, and the optional ↻ retry and copy actions after
//! it (`app/docs/inline-errors.md`). Errors never show as text below.
//!
//! The ⚠ and each action are tab stops, and each shows its tooltip on
//! keyboard focus as well as on hover.

use std::{cell::RefCell, rc::Rc};

use super::{IconButton, KitTooltip, icon, outline_ring};
use crate::short_text::{Limit, clip};
use crate::theme::*;
use gpui_cn::TooltipTrigger;
use gpui_kit::{
    AnyView, App, AppContext as _, Bounds, ClickEvent, ClipboardItem, Context, ElementId,
    FocusHandle, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    Render, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, assets::IconName, canvas, div, px,
};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What the ⚠'s tooltip says: the error's non-empty lines joined with
/// " · ", clipped at `Limit::Notification`.
pub(crate) fn error_summary(error: &str) -> String {
    let joined = error
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    clip(&joined, Limit::Notification)
}

/// The ⚠'s accessible name.
pub(crate) fn error_label(error: &str) -> String {
    format!("Error: {}", error_summary(error))
}

/// A tooltip that shows while its owner holds keyboard focus, through the
/// same overlay and requester bookkeeping as a hover tooltip.
struct FocusTip {
    focus: FocusHandle,
    trigger: Rc<TooltipTrigger>,
    text: Rc<RefCell<SharedString>>,
    _focus: [Subscription; 2],
}

/// The keyed focus tip for `key`. `wrap` picks the tooltip's look.
fn focus_tip(
    key: ElementId,
    focus: Option<FocusHandle>,
    text: SharedString,
    wrap: bool,
    window: &mut Window,
    cx: &mut App,
) -> (FocusHandle, Rc<TooltipTrigger>) {
    let tip = window.use_keyed_state(key.clone(), cx, |window, cx| {
        // An explicit handle is a tab stop only through its own flag.
        let focus = focus.unwrap_or_else(|| cx.focus_handle().tab_stop(true));
        let text = Rc::new(RefCell::new(SharedString::default()));
        let shown = text.clone();
        let trigger = Rc::new(TooltipTrigger::new(key, None, move |cx| -> AnyView {
            let text = shown.borrow().clone();
            if wrap {
                KitTooltip::build(text, None, cx)
            } else {
                let inner = gpui_cn::Tooltip::build(text.clone(), cx);
                cx.new(|_| ActionTooltip { text, inner }).into()
            }
        }));
        let show = trigger.clone();
        let hide = trigger.clone();
        let subscriptions = [
            window.on_focus_in(&focus, cx, move |window, cx| {
                if window.last_input_was_keyboard() {
                    show.hovered(true, window, cx);
                }
            }),
            window.on_focus_out(&focus, cx, move |_, window, cx| {
                hide.hovered(false, window, cx);
            }),
        ];
        FocusTip {
            focus,
            trigger,
            text,
            _focus: subscriptions,
        }
    });
    let tip = tip.read(cx);
    tip.text.replace(text);
    (tip.focus.clone(), tip.trigger.clone())
}

/// An action's focus tooltip: gpui-cn's, the same one its hover shows,
/// named for its text so UI tests can find it.
struct ActionTooltip {
    text: SharedString,
    inner: AnyView,
}

impl Render for ActionTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("action-tooltip")
            .test_support()
            .role(Role::Tooltip)
            .aria_label(self.text.clone())
            .child(self.inner.clone())
    }
}

fn keyboard_focused(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// Records `trigger`'s bounds from an absolute child that fills its parent.
fn bounds_tracker(trigger: &TooltipTrigger) -> impl IntoElement {
    let track = trigger.track_bounds();
    canvas(
        move |bounds: Bounds<Pixels>, window, cx| track(bounds, window, cx),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// An icon action after the ⚠: ↻ retry or copy.
struct Action {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    on_click: ClickHandler,
}

/// The red ⚠ for one error, and its optional actions.
#[derive(IntoElement)]
pub(crate) struct ErrorMark {
    id: ElementId,
    error: SharedString,
    alert: bool,
    actions: Vec<Action>,
}

impl ErrorMark {
    /// The ⚠ for `error`. `id` names the ⚠ itself.
    pub(crate) fn new(id: impl Into<ElementId>, error: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            error: error.into(),
            alert: false,
            actions: Vec::new(),
        }
    }

    /// A ↻ after the ⚠ that runs today's Retry. `label` is today's Retry
    /// label, for example "Retry loading spec".
    pub(crate) fn retry(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(Action {
            id: id.into(),
            icon: IconName::RotateCw,
            label: label.into(),
            on_click: Rc::new(handler),
        });
        self
    }

    /// A copy button after the ⚠ that copies the full error, for output too
    /// long for the tooltip.
    pub(crate) fn copy(mut self, id: impl Into<ElementId>) -> Self {
        let error = self.error.clone();
        self.actions.push(Action {
            id: id.into(),
            icon: IconName::Copy,
            label: "Copy error".into(),
            on_click: Rc::new(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(error.to_string()))
            }),
        });
        self
    }

    /// Announce the ⚠ to screen readers when it appears, for an error that
    /// was an alert before.
    pub(crate) fn alert(mut self) -> Self {
        self.alert = true;
        self
    }
}

impl RenderOnce for ErrorMark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let summary: SharedString = error_summary(&self.error).into();
        let (focus, trigger) = focus_tip(
            ElementId::NamedChild(self.id.clone().into(), "error-tip".into()),
            None,
            summary.clone(),
            true,
            window,
            cx,
        );
        let hover = trigger.clone();
        let ring = keyboard_focused(&focus, window);
        let mark = div()
            .id(self.id.clone())
            .test_support()
            .role(if self.alert { Role::Alert } else { Role::Image })
            .aria_label(format!("Error: {summary}"))
            .track_focus(&focus)
            .tab_index(0)
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(ICON))
            .rounded(px(SETTINGS_CHIP_RADIUS))
            .shadow(if ring {
                outline_ring(BACKGROUND, 1.)
            } else {
                Vec::new()
            })
            .on_hover(move |hovered, window, cx| hover.hovered(*hovered, window, cx))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                TooltipTrigger::pressed(window, cx)
            })
            .child(icon(IconName::TriangleAlert, ICON, RED))
            .child(bounds_tracker(&trigger));
        let actions = self.actions.into_iter().map(|action| {
            let (focus, trigger) = focus_tip(
                ElementId::NamedChild(action.id.clone().into(), "error-action-tip".into()),
                None,
                action.label.clone(),
                false,
                window,
                cx,
            );
            let on_click = action.on_click;
            div()
                .relative()
                .flex_none()
                .child(
                    IconButton::new(action.id, action.icon, action.label)
                        .track_focus(&focus)
                        .on_click(move |event, window, cx| on_click(event, window, cx)),
                )
                .child(bounds_tracker(&trigger))
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .child(mark)
            .children(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Entity, TestAppContext, prelude::FluentBuilder as _};

    /// Errors show as the shared ⚠, never as red text (`app/DESIGN.md`,
    /// Inline errors). Red text stays only for deletion counts and the
    /// confirm-delete button; the kit paints its own reds.
    #[test]
    fn no_view_renders_error_text_in_red() {
        fn allowed(before: &str, after: &str) -> bool {
            let after: String = after.chars().take(80).collect();
            let before: String = {
                let chars: Vec<char> = before.chars().collect();
                chars[chars.len().saturating_sub(200)..].iter().collect()
            };
            after.contains("deletions")
                || after.contains('\u{2212}')
                || before.contains(".label(\"Delete\")")
        }
        fn scan(path: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if name != "kit" && name != "tests" {
                        scan(&path, found);
                    }
                } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                    let source = std::fs::read_to_string(&path)
                        .unwrap()
                        .split_whitespace()
                        .collect::<String>();
                    for pattern in [
                        "text_color(rgb(RED))",
                        "text_color(row_ink(RED))",
                        "text_color(ink(RED))",
                    ] {
                        for (at, _) in source.match_indices(pattern) {
                            let (before, after) = source.split_at(at);
                            if !allowed(before, &after[pattern.len()..]) {
                                found.push(path.display().to_string());
                            }
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        scan(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(
            found.is_empty(),
            "Show errors with ui::kit::ErrorMark, not red text: {found:?}"
        );
        // The check catches a red error line, and lets deletion counts pass.
        let red = ".child(div().text_color(rgb(RED)).child(error))";
        assert!(!allowed(red, &red[red.find(")).").unwrap() + 3..]));
        assert!(allowed(
            "",
            ".child(format!(\"\u{2212}{}\",file.deletions))"
        ));
    }

    #[test]
    fn the_tooltip_joins_lines_and_clips_at_the_notification_limit() {
        assert_eq!(error_summary("Missing spec"), "Missing spec");
        assert_eq!(
            error_summary("\n  t1: merge failed \n\n t2:  conflict\n"),
            "t1: merge failed · t2: conflict"
        );
        let long = "word ".repeat(40);
        let summary = error_summary(&long);
        assert!(summary.chars().count() <= Limit::Notification.chars());
        assert!(summary.ends_with('…'));
        assert_eq!(error_label("Missing spec"), "Error: Missing spec");
        assert_eq!(error_summary(" \n "), "");
    }

    struct Host {
        error: Option<String>,
        alert: bool,
        retries: usize,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(540.))
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(div().id("before").test_support().child("Spec title"))
                .children(self.error.clone().map(|error| {
                    ErrorMark::new("spec-error", error)
                        .when(self.alert, ErrorMark::alert)
                        .retry(
                            "retry-spec",
                            "Retry loading spec",
                            cx.listener(|host, _, _, cx| {
                                host.retries += 1;
                                cx.notify();
                            }),
                        )
                        .copy("copy-spec-error")
                }))
        }
    }

    fn host(
        cx: &mut TestAppContext,
        error: &str,
        alert: bool,
    ) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<Host>) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut host = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|_| Host {
                error: Some(error.into()),
                alert,
                retries: 0,
            });
            host = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        // Focus events reach listeners only in the active window.
        cx.update_window(window.into(), |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        (window, host.unwrap())
    }

    /// The label of the tooltip on screen after the overlay's delay.
    fn shown_tooltip(
        window: gpui_kit::WindowHandle<gpui_kit::base::Root>,
        cx: &mut TestAppContext,
    ) -> Option<String> {
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(700));
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            ["kit-tooltip", "action-tooltip"]
                .into_iter()
                .filter_map(|id| window.try_find(id))
                .find(|tooltip| tooltip.visible())
                .map(|tooltip| tooltip.label().unwrap_or_default().to_owned())
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn the_mark_is_a_red_warning_named_for_its_error(cx: &mut TestAppContext) {
        let (window, _) = host(cx, "Missing spec\nline 96", false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let mark = window.find("spec-error");
            assert_eq!(mark.label(), Some("Error: Missing spec · line 96"));
            assert_eq!(mark.role(), Some(Role::Image));
            assert_eq!(mark.bounds().size.width, px(ICON));
            let title = window.find("before").bounds();
            assert!(mark.bounds().left() >= title.right(), "after the name");
            let retry = window.find("retry-spec");
            assert_eq!(retry.label(), Some("Retry loading spec"));
            assert!(retry.bounds().left() >= mark.bounds().right());
            assert_eq!(window.find("copy-spec-error").label(), Some("Copy error"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn an_alert_mark_keeps_the_alert_role(cx: &mut TestAppContext) {
        let (window, _) = host(cx, "Approve failed", true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("spec-error").role(), Some(Role::Alert));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn hovering_the_mark_shows_the_error(cx: &mut TestAppContext) {
        let (window, _) = host(cx, "Missing spec", false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.hover("spec-error", cx);
        })
        .unwrap();
        assert_eq!(shown_tooltip(window, cx).as_deref(), Some("Missing spec"));
    }

    #[gpui_kit::test]
    fn the_keyboard_reaches_the_mark_and_its_actions_and_shows_their_tooltips(
        cx: &mut TestAppContext,
    ) {
        let (window, host) = host(cx, "Missing spec", false);
        let order = |window: &mut Window| {
            ["spec-error", "retry-spec", "copy-spec-error"]
                .into_iter()
                .find(|id| window.find(*id).focused() == Some(true))
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(order(window), None);
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(order(window), Some("spec-error"));
        })
        .unwrap();
        assert_eq!(shown_tooltip(window, cx).as_deref(), Some("Missing spec"));
        cx.update_window(window.into(), |_, window, cx| {
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(order(window), Some("retry-spec"));
        })
        .unwrap();
        assert_eq!(
            shown_tooltip(window, cx).as_deref(),
            Some("Retry loading spec")
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.read_entity(&host, |host, _| host.retries), 1);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(order(window), Some("copy-spec-error"));
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("Missing spec".into())
        );
    }
}
