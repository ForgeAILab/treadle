//! Loading views: what a surface shows while its data has not come from the
//! server yet. A loading view says only that it is loading.
//!
//! Bars are the kit's [`Skeleton`] in the `HOVER` fill, because the kit's
//! own fill nearly disappears on `PANEL`. They pulse from full to half
//! opacity over two seconds and hold still at half under reduced motion.
//! The kit [`Spinner`] stands in where a pane has no shape to imitate.

use gpui_cn::{Skeleton, Spinner};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::theme::*;
use crate::tree_row::geometry;

/// A label bar's height: a line of small text without its leading.
pub(crate) const BAR_HEIGHT: f32 = 10.;

/// The label widths of the placeholder rows, so the list reads as rows of
/// different names. Always three rows: the skeleton never guesses how many
/// there will be.
const ROW_WIDTHS: [f32; 3] = [56., 118., 86.];

/// The width of a trailing count bar, where a row's count sits.
const COUNT_WIDTH: f32 = 18.;

/// A skeleton bar `width` wide. The caller can restyle it, for example to an
/// icon square.
pub(crate) fn bar(id: impl Into<ElementId>, width: f32, cx: &mut App) -> Skeleton {
    follow_system_motion(cx);
    Skeleton::new(id)
        .flex_none()
        .w(px(width))
        .h(px(BAR_HEIGHT))
        .rounded(px(ROW_RADIUS))
        .bg(rgb(HOVER))
}

/// Where a placeholder row puts its bars, matching the rows it stands for.
struct Rows {
    /// Space outside each row, both sides.
    margin: f32,
    /// From the row's left edge to the icon square.
    left: f32,
    /// From the label bar's end to the row's right edge.
    right: f32,
    /// Between the icon square, the label bar and the trailing bar.
    gap: f32,
    /// Between rows.
    spacing: f32,
    /// The trailing bar's width.
    trailing: f32,
}

/// Three placeholder rows: an icon square, a label bar, and a trailing bar
/// on the second and third rows. The group is one status named "Loading";
/// the bars inside carry no role.
fn rows(id: impl Into<ElementId>, shape: Rows, cx: &mut App) -> AnyElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label("Loading")
        .test_support()
        .flex()
        .flex_col()
        .gap(px(shape.spacing))
        .children(ROW_WIDTHS.iter().enumerate().map(|(index, width)| {
            div()
                .mx(px(shape.margin))
                .h(px(ROW))
                .min_w_0()
                .pl(px(shape.left))
                .pr(px(shape.right))
                .flex()
                .items_center()
                .gap(px(shape.gap))
                .child(bar(format!("loading-icon-{index}"), ICON, cx).h(px(ICON)))
                .child(div().flex_1().min_w_0().child(bar(
                    format!("loading-label-{index}"),
                    *width,
                    cx,
                )))
                .when(index > 0, |row| {
                    row.child(bar(format!("loading-count-{index}"), shape.trailing, cx))
                })
        }))
        .into_any_element()
}

/// Placeholder rows in tree-row geometry at `depth`, with a count bar where
/// the rows' counts sit.
pub(crate) fn tree_rows(id: impl Into<ElementId>, depth: usize, cx: &mut App) -> AnyElement {
    rows(
        id,
        Rows {
            margin: ROW_INSET,
            left: geometry(depth).icon_x,
            right: SPACE_2,
            gap: SPACE_1,
            spacing: 0.,
            trailing: COUNT_WIDTH,
        },
        cx,
    )
}

/// The width of a trailing status bar, where a list row's status word sits.
const STATUS_WIDTH: f32 = 48.;

/// Placeholder rows for a bordered list such as Home's workspaces: a status
/// bar where each row's status sits.
pub(crate) fn list_rows(id: impl Into<ElementId>, cx: &mut App) -> AnyElement {
    rows(
        id,
        Rows {
            margin: 0.,
            left: SPACE_2 + 1.,
            right: SPACE_2 + 1.,
            gap: SPACE_2,
            spacing: SPACE_2,
            trailing: STATUS_WIDTH,
        },
        cx,
    )
}

/// Placeholder text lines, one bar of each width, grouped as one status
/// named "Loading".
pub(crate) fn lines(id: impl Into<ElementId>, widths: &[f32], cx: &mut App) -> AnyElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label("Loading")
        .test_support()
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .children(
            widths
                .iter()
                .enumerate()
                .map(|(index, width)| bar(format!("loading-line-{index}"), *width, cx)),
        )
        .into_any_element()
}

/// The kit spinner at 16 px in `MUTED`, named "Loading" for assistive
/// technology. It holds still under reduced motion.
pub(crate) fn spinner(id: impl Into<ElementId>, cx: &mut App) -> Spinner {
    follow_system_motion(cx);
    Spinner::new(id).size(px(ICON_LG)).text_color(rgb(MUTED))
}

/// A pane's loading view: the spinner centered, with no text.
pub(crate) fn pane(id: impl Into<ElementId>, cx: &mut App) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(spinner(id, cx))
}

/// Kit loops read `App::reduce_motion`, which gpui-base reads from macOS
/// only at launch. The first loading view starts following the system's
/// Reduce motion switch for the rest of the run, so a pulse or spinner on
/// screen holds still as soon as it is turned on. Base leaves the flag
/// alone when the app's own setting has taken it over.
fn follow_system_motion(cx: &mut App) {
    struct Following(#[allow(dead_code)] Option<system_motion::Observer>);
    impl Global for Following {}
    if cx.has_global::<Following>() {
        return;
    }
    // Base never consults the platform under the test scheduler.
    let observer = (!cfg!(test)).then(|| system_motion::Observer::new(cx));
    cx.set_global(Following(observer));
}

#[cfg(target_os = "macos")]
mod system_motion {
    use ::objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use block2::RcBlock;
    use gpui_kit::App;
    use objc2_foundation::NSString;

    /// An `NSWorkspace` accessibility-display observer that re-reads the
    /// system preference and repaints every window.
    pub(super) struct Observer {
        center: Retained<AnyObject>,
        token: Retained<AnyObject>,
    }

    impl Observer {
        pub(super) fn new(cx: &App) -> Self {
            let async_cx = cx.to_async();
            let callback = RcBlock::new(move |_: *mut AnyObject| {
                async_cx.update(|cx| {
                    gpui_kit::base::apply_system_reduce_motion(cx);
                    cx.refresh_windows();
                });
            });
            unsafe {
                let workspace: Retained<AnyObject> =
                    msg_send![class!(NSWorkspace), sharedWorkspace];
                let center: Retained<AnyObject> = msg_send![&workspace, notificationCenter];
                let queue: Retained<AnyObject> = msg_send![class!(NSOperationQueue), mainQueue];
                let name = NSString::from_str(
                    "NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification",
                );
                let token = msg_send![&center, addObserverForName: &*name, object: std::ptr::null::<AnyObject>(), queue: &*queue, usingBlock: &*callback];
                Self { center, token }
            }
        }
    }

    impl Drop for Observer {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![&self.center, removeObserver: &*self.token];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system_motion {
    pub(super) struct Observer;

    impl Observer {
        pub(super) fn new(_: &gpui_kit::App) -> Self {
            Self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use std::{cell::Cell, rc::Rc, time::Duration};

    struct Host {
        loading: fn(&mut App) -> AnyElement,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(PROJECT_WIDTH))
                .h(px(200.))
                .child((self.loading)(cx))
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
    }

    fn open(
        cx: &mut TestAppContext,
        loading: fn(&mut App) -> AnyElement,
    ) -> (WindowHandle<gpui_kit::base::Root>, Entity<Host>) {
        let mut host = None;
        let window = cx.open_window(size(px(400.), px(240.)), |window, cx| {
            let view = cx.new(|_| Host { loading });
            host = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        (window, host.unwrap())
    }

    fn rows(cx: &mut App) -> AnyElement {
        tree_rows("sidebar-loading", 1, cx)
    }

    #[gpui_kit::test]
    fn tree_rows_are_one_loading_status_of_row_shaped_bars(cx: &mut TestAppContext) {
        init(cx);
        let (window, _) = open(cx, rows);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let group = window.find("sidebar-loading");
            assert_eq!(group.role(), Some(Role::Status));
            assert_eq!(group.label(), Some("Loading"));
            assert_eq!(group.bounds().size.height, px(3. * ROW));
            let scope = window.within("sidebar-loading");
            let icon_x = px(ROW_INSET + geometry(1).icon_x);
            let count_right = px(PROJECT_WIDTH - ROW_INSET - SPACE_2);
            for (index, width) in ROW_WIDTHS.into_iter().enumerate() {
                let top = px(index as f32 * ROW);
                let icon = scope.find(format!("loading-icon-{index}"));
                assert_eq!(icon.role(), None, "bars are not announced");
                let icon = icon.bounds();
                assert_eq!((icon.left(), icon.size), (icon_x, size(px(ICON), px(ICON))));
                assert_eq!(icon.center().y, top + px(ROW / 2.));
                let label = scope.find(format!("loading-label-{index}")).bounds();
                assert_eq!(label.left(), icon.right() + px(SPACE_1));
                assert_eq!(label.size, size(px(width), px(BAR_HEIGHT)));
                assert_eq!(label.center().y, icon.center().y);
                let count = scope.try_find(format!("loading-count-{index}"));
                assert_eq!(count.is_some(), index > 0, "row {index}");
                if let Some(count) = count {
                    let count = count.bounds();
                    assert_eq!(count.size, size(px(COUNT_WIDTH), px(BAR_HEIGHT)));
                    assert_eq!(count.right(), count_right);
                }
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn bars_take_the_hover_fill_and_row_radius(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| {
            let mut bar = bar("bar", 40., cx);
            let style = bar.style();
            assert_eq!(style.background, Some(rgb(HOVER).into()));
            assert_eq!(
                style.corner_radii.top_left,
                Some(AbsoluteLength::from(px(ROW_RADIUS)))
            );
        });
    }

    fn loading_pane(cx: &mut App) -> AnyElement {
        pane("pane-loading", cx).into_any_element()
    }

    #[gpui_kit::test]
    fn the_pane_is_a_centered_16px_spinner_named_loading(cx: &mut TestAppContext) {
        init(cx);
        let (window, _) = open(cx, loading_pane);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let spinner = window.find("pane-loading");
            assert_eq!(spinner.role(), Some(Role::Status));
            assert_eq!(spinner.label(), Some("Loading"));
            let bounds = spinner.bounds();
            assert_eq!(bounds.size, size(px(ICON_LG), px(ICON_LG)));
            assert_eq!(bounds.center(), point(px(PROJECT_WIDTH / 2.), px(100.)));
        })
        .unwrap();
    }

    /// How many times the loop clock asks the host to repaint over a
    /// second, rendering a frame every 100 ms.
    fn repaints_in_a_second(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        host: &Entity<Host>,
    ) -> usize {
        let count = Rc::new(Cell::new(0));
        let seen = count.clone();
        let _observer = cx.update(|cx| cx.observe(host, move |_, _| seen.set(seen.get() + 1)));
        for _ in 0..10 {
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.background_executor
                .advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        count.get()
    }

    #[gpui_kit::test]
    fn the_pulse_and_spinner_repaint_and_hold_still_under_reduced_motion(cx: &mut TestAppContext) {
        init(cx);
        for loading in [rows as fn(&mut App) -> AnyElement, loading_pane] {
            let (window, host) = open(cx, loading);
            let window: AnyWindowHandle = window.into();
            cx.update(|cx| cx.set_reduce_motion(false));
            assert!(repaints_in_a_second(cx, window, &host) >= 9);
            cx.update(|cx| cx.set_reduce_motion(true));
            // The tick the last moving frame asked for still lands once.
            repaints_in_a_second(cx, window, &host);
            assert_eq!(repaints_in_a_second(cx, window, &host), 0);
            cx.update(|cx| cx.set_reduce_motion(false));
        }
    }
}
