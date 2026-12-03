//! Shared window chrome, including when no project is selected.

use super::*;
use crate::workbench::Connection;

pub(super) fn log_ui_stall(due: Instant, now: Instant) {
    static LAST_REPORT: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    if let Some(message) = ui_stall_message(due, now, &mut LAST_REPORT.lock().unwrap()) {
        eprintln!("{message}");
    }
}

fn ui_stall_message(
    due: Instant,
    now: Instant,
    last_report: &mut Option<Instant>,
) -> Option<String> {
    let late = now.saturating_duration_since(due);
    if late <= Duration::from_secs(2) || last_report.is_some_and(|last| last >= due) {
        return None;
    }
    *last_report = Some(now);
    Some(format!(
        "app UI thread stalled for {:.3}s",
        late.as_secs_f64()
    ))
}

fn connection_hint(connection: Connection, error: Option<&str>) -> String {
    if connection != Connection::Reconnecting {
        return connection.label().into();
    }
    let reason = error
        .unwrap_or_default()
        .trim_start_matches("Reconnecting…")
        .trim();
    let reason = reason.strip_prefix("/api/state: ").unwrap_or(reason);
    if reason.is_empty() {
        connection.label().into()
    } else {
        format!("{} {reason}", connection.label())
    }
}

fn connection_mark(connection: Connection) -> Div {
    let hint = connection.label().to_owned();
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .text_color(rgb(if connection == Connection::Reconnecting {
            AMBER
        } else {
            MUTED
        }))
        .map(|mark| match connection.warning_icon() {
            Some(name) => mark.child(icon(name).text_color(rgb(connection.color()))),
            None => mark.child(
                div()
                    .size(px(6.))
                    .rounded_full()
                    .bg(rgb(connection.color())),
            ),
        })
        .child(
            div()
                .id("title-connection")
                .test_support()
                .role(Role::Label)
                .aria_label(hint.clone())
                .tooltip(move |_, cx| LiveTooltip::build(TooltipText::Name(hint.clone()), cx))
                .child(connection.label()),
        )
}

#[cfg(test)]
#[path = "window_chrome/server_tests.rs"]
mod server_tests;

fn server_details<Z: chrono::TimeZone>(
    connection: Connection,
    server: Option<&daemon::ServerStatus>,
    error: Option<&str>,
    zone: &Z,
) -> String
where
    Z::Offset: std::fmt::Display,
{
    if connection != Connection::Stopped {
        return connection_hint(connection, error);
    }
    let (time, reason) =
        status_bar::stopped_at(server.and_then(|server| server.stop.as_ref()), zone);
    let mut text = "Stopped".to_owned();
    if let Some(time) = time {
        text.push_str(&format!(" {time}"));
    }
    if let Some(reason) = reason {
        text.push_str(&format!(" · {reason}"));
    }
    text
}

fn server_popup(
    connection: Connection,
    server: Option<&daemon::ServerStatus>,
    error: Option<&str>,
    endpoint: String,
    update_status: Option<&'static str>,
    on_details: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let detail = server_details(connection, server, error, &chrono::Local);
    let starting = server.is_some_and(|server| server.starting);
    let popup = kit::popover()
        .id("server-details-popup")
        .test_support()
        .role(Role::Group)
        .aria_label("Machine server details")
        .min_w(px(ROW * 9.))
        .max_w(px(ROW * 14.))
        .p(px(SPACE_3))
        .flex()
        .flex_col()
        .gap(px(SPACE_3))
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(TEXT));
    if let Some(phase) = update_status {
        return popup
            .child(
                div()
                    .id("server-update-phase")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(phase)
                    .child(phase),
            )
            .child(
                Button::new("popup-server-update-details")
                    .label("Details")
                    .accessibility_label("Show server update details")
                    .h(px(CONTROL))
                    .on_click(move |_, window, cx| on_details(window, cx)),
            )
            .into_any_element();
    }
    popup
        .child(
            div()
                .id("server-stop-details")
                .test_support()
                .role(Role::Label)
                .aria_label(detail.clone())
                .child(detail),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .child(
                    Button::new("popup-start-server")
                        .label(if starting {
                            "Starting server…"
                        } else {
                            "Start server"
                        })
                        .accessibility_label(if starting {
                            "Starting the machine server"
                        } else {
                            "Start the machine server"
                        })
                        .h(px(CONTROL))
                        .loading(starting)
                        .disabled(starting)
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(
                                Box::new(crate::workbench::ManageProject {
                                    endpoint: endpoint.clone(),
                                    operation: "start".into(),
                                }),
                                cx,
                            )
                        }),
                )
                .children(
                    server
                        .and_then(|server| server.start_failed.clone())
                        .filter(|_| !starting)
                        .map(|error| {
                            kit::ErrorMark::new("popup-server-start-error", error).alert()
                        }),
                ),
        )
        .into_any_element()
}

fn server_control(
    connection: Connection,
    notice: &daemon_update::Notice,
    error: Option<&str>,
    endpoint: String,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    on_details: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let starting = notice.server.as_ref().is_some_and(|server| server.starting);
    let update_status = notice
        .updating()
        .then(|| notice.status().unwrap_or("Updating server…"));
    let busy = starting || update_status.is_some();
    if !busy && connection.warning_icon().is_none() {
        return connection_mark(connection).into_any_element();
    }
    let label = if update_status.is_some() {
        "Updating server…"
    } else if starting {
        "Starting server…"
    } else {
        connection.label()
    };
    let server = notice.server.clone();
    let open = notice.server_popup_open;
    let error = error.map(str::to_owned);
    let on_change = Rc::new(on_change);
    let activate = on_change.clone();
    gpui_kit::base::Popover::new("title-server-popover")
        .open(open)
        .anchor(gpui_kit::Anchor::TopRight)
        .offset(px(SPACE_1))
        .trigger(
            Button::new("title-connection")
                .ghost()
                .accessibility_label(label)
                .map(|button| {
                    if busy {
                        button
                            .child(gpui_cn::Spinner::new("title-server-loading").size(px(ICON)))
                            .child(label)
                    } else {
                        button.label(label).icon(
                            icon(connection.warning_icon().unwrap())
                                .text_color(rgb(connection.color())),
                        )
                    }
                })
                .h(px(CONTROL))
                .px(px(SPACE_1))
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(if !busy && connection == Connection::Reconnecting {
                    AMBER
                } else {
                    MUTED
                }))
                .on_click(move |event, window, cx| {
                    if matches!(event, ClickEvent::Keyboard(_)) {
                        activate(!open, window, cx);
                    }
                }),
        )
        .on_open_change(move |open, window, cx| on_change(*open, window, cx))
        .content(move |_, _, _| {
            server_popup(
                connection,
                server.as_ref(),
                error.as_deref(),
                endpoint,
                update_status,
                on_details,
            )
        })
        .into_any_element()
}

pub(super) fn settings_control(has_project: bool) -> (bool, &'static str) {
    if has_project {
        (true, "Settings")
    } else {
        (false, "Open a project first")
    }
}

pub(super) fn title_bar(
    title: impl IntoElement,
    connection: Option<Connection>,
    tooltips: &Rc<RefCell<IconTooltips>>,
) -> TitleBar {
    title_bar_with_mark(
        title,
        connection.map(|connection| connection_mark(connection).into_any_element()),
        tooltips,
    )
}

pub(super) fn title_bar_with_server(
    title: impl IntoElement,
    connection: Connection,
    notice: &daemon_update::Notice,
    error: Option<&str>,
    endpoint: String,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    on_details: impl Fn(&mut Window, &mut App) + 'static,
    tooltips: &Rc<RefCell<IconTooltips>>,
) -> TitleBar {
    title_bar_with_mark(
        title,
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .child(server_control(
                    connection, notice, error, endpoint, on_change, on_details,
                ))
                .children(error.map(|error| {
                    kit::ErrorMark::new("board-write-error", error.to_owned()).alert()
                }))
                .into_any_element(),
        ),
        tooltips,
    )
}

fn title_bar_with_mark(
    title: impl IntoElement,
    connection: Option<AnyElement>,
    tooltips: &Rc<RefCell<IconTooltips>>,
) -> TitleBar {
    let (settings_enabled, settings_hint) = settings_control(connection.is_some());
    TitleBar::new()
        .inset(false)
        .pl(px(if cfg!(target_os = "macos") {
            TRAFFIC_LIGHT_PADDING
        } else {
            SPACE_3
        }))
        .pt_0()
        .h(px(TITLE_HEIGHT))
        .bg(rgb(CHROME))
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .h_full()
                .line_height(px(16.))
                .gap(px(SPACE_2))
                .min_w_0()
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(TEXT))
                .child(title),
        )
        .child(
            div()
                .id("title-actions")
                .role(Role::Group)
                .aria_label("Workbench controls")
                .h_full()
                .flex()
                .items_center()
                .flex_none()
                .gap(px(SPACE_2))
                .text_size(px(SMALL_TEXT))
                .line_height(px(16.))
                .text_color(rgb(MUTED))
                .children(connection)
                .child(
                    icon_button(
                        "settings-window",
                        IconName::Settings,
                        settings_hint,
                        tooltips,
                        |_, _, cx| crate::workbench::show_settings(cx),
                    )
                    .disabled(!settings_enabled)
                    .when(!settings_enabled, |button| button.tooltip(settings_hint))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
                ),
        )
}

pub(super) fn status_surface() -> Div {
    div()
        .h(px(STATUS_HEIGHT))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .bg(rgb(CHROME))
        .border_t_1()
        .border_color(rgb(BORDER))
        .text_size(px(SMALL_TEXT))
}

pub(super) fn status_bar(
    controls: impl IntoElement,
    on_sessions: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    status_surface()
        .child(div().flex_1().min_w_0().h_full().child(controls))
        .child(
            Button::new("all-sessions")
                .ghost()
                .label("Sessions")
                .accessibility_label("Sessions across all projects")
                .icon(icon(IconName::Activity))
                .h(px(CONTROL))
                .w(px(ROW * 4.))
                .on_click(on_sessions),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn reconnecting_uses_amber_and_one_readable_connection_phrase() {
        let mut reconnecting = connection_mark(Connection::Reconnecting);
        assert_eq!(reconnecting.style().text.color, Some(rgb(AMBER).into()));
        assert_eq!(Connection::Reconnecting.color(), AMBER);
        assert_eq!(Connection::Connected.color(), GREEN);
        assert_eq!(
            connection_hint(
                Connection::Reconnecting,
                Some("Reconnecting… /api/state: Connection timed out after 2s")
            ),
            "Reconnecting… Connection timed out after 2s"
        );
        assert_eq!(
            connection_hint(
                Connection::Reconnecting,
                Some("Reconnecting… Terminal output delayed")
            ),
            "Reconnecting… Terminal output delayed"
        );
        assert_eq!(
            connection_hint(Connection::Reconnecting, None),
            "Reconnecting…"
        );
        assert_eq!(connection_hint(Connection::Connected, None), "Connected");
    }

    #[test]
    fn stopped_and_reconnecting_marks_use_semantic_warning_ink() {
        for (connection, color) in [
            (Connection::Stopped, MUTED),
            (Connection::Reconnecting, AMBER),
        ] {
            let mut mark = connection_mark(connection);
            assert_eq!(mark.style().text.color, Some(rgb(color).into()));
            assert_eq!(connection.warning_icon(), Some(IconName::TriangleAlert));
        }
        let mut connected = connection_mark(Connection::Connected);
        assert_eq!(connected.style().text.color, Some(rgb(MUTED).into()));
        assert_eq!(Connection::Connected.warning_icon(), None);
    }

    #[test]
    fn ui_stall_logs_duration_once_across_delayed_project_timers() {
        let due = Instant::now();
        let mut last = None;
        assert_eq!(
            ui_stall_message(due, due + Duration::from_secs(2), &mut last),
            None
        );
        let resumed = due + Duration::from_millis(2345);
        assert_eq!(
            ui_stall_message(due, resumed, &mut last).as_deref(),
            Some("app UI thread stalled for 2.345s")
        );
        assert_eq!(
            ui_stall_message(due + Duration::from_millis(20), resumed, &mut last),
            None
        );
        let next = resumed + Duration::from_secs(1);
        assert!(ui_stall_message(next, next + Duration::from_secs(3), &mut last).is_some());
    }

    #[test]
    fn empty_and_project_windows_share_the_chrome_surface() {
        for connection in [None, Some(Connection::Connected)] {
            let mut title = title_bar("Treadle", connection, &Rc::default());
            assert_eq!(title.style().size.height, Some(px(TITLE_HEIGHT).into()));
            assert_eq!(title.style().background, Some(rgb(CHROME).into()));
            assert_eq!(title.style().border_widths.bottom, Some(px(1.).into()));
            let mut status = status_bar(div(), |_, _, _| {});
            assert_eq!(status.style().size.height, Some(px(STATUS_HEIGHT).into()));
            assert_eq!(status.style().background, Some(rgb(CHROME).into()));
            assert_eq!(status.style().border_widths.top, Some(px(1.).into()));
        }
        assert_eq!(settings_control(false), (false, "Open a project first"));
        assert_eq!(settings_control(true), (true, "Settings"));
    }
}
