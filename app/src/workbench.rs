use gpui_kit::*;

use crate::{
    daemon::Endpoint,
    settings::{Config, Settings},
    theme::*,
};

actions!(
    workbench_window,
    [OpenSettings, CloseSettings, EscapeSettings]
);

#[derive(Clone, Debug, Default, PartialEq, Action)]
#[action(namespace = workbench_window, no_json)]
pub struct RevealSettledTask {
    pub endpoint: String,
    pub task: String,
}

#[derive(Clone, Debug, Default, PartialEq, Action)]
#[action(namespace = workbench_window, no_json)]
pub struct ManageProject {
    pub endpoint: String,
    pub operation: String,
}

/// A project's connection. Stopped and lease-level Reconnecting come from the
/// machine server state (`daemon::server_status`), so every surface agrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connected,
    Reconnecting,
    Stopped,
}

impl Connection {
    /// Cached board data shown while Stopped uses the muted style of an ended
    /// terminal tab (`workspace_ui`), 55% opacity.
    pub const STALE_OPACITY: f32 = 0.55;

    /// Opacity for cached board data under this connection.
    pub fn data_opacity(self) -> f32 {
        if self == Self::Stopped {
            Self::STALE_OPACITY
        } else {
            1.
        }
    }

    /// A live lease state overrides the project's own poll health; without a
    /// lease (TCP attachments, tests) the poll health decides.
    pub fn from_server(
        server: Option<crate::daemon::ServerConnection>,
        polls_failing: bool,
    ) -> Self {
        use crate::daemon::ServerConnection;
        match server {
            Some(ServerConnection::Stopped) => Self::Stopped,
            Some(ServerConnection::Reconnecting) => Self::Reconnecting,
            _ if polls_failing => Self::Reconnecting,
            _ => Self::Connected,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::Reconnecting => "Reconnecting…",
            Self::Stopped => "Server stopped",
        }
    }
    pub fn color(self) -> u32 {
        match self {
            Self::Connected => GREEN,
            Self::Reconnecting => AMBER,
            Self::Stopped => RED,
        }
    }

    pub fn warning_icon(self) -> Option<gpui_kit::assets::IconName> {
        (self != Self::Connected).then_some(gpui_kit::assets::IconName::TriangleAlert)
    }
    /// The project folder badge: red while Stopped, otherwise its activity.
    pub fn badge(self) -> Option<u32> {
        (self == Self::Stopped).then_some(RED)
    }
}

pub struct Workbench {
    pub projects: Vec<ProjectContext>,
    pub projects_ready: bool,
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub config: Option<Config>,
    pub config_version: u64,
    settings: Option<AnyWindowHandle>,
    settings_view: Option<WeakEntity<Settings>>,
    pub project_name: Option<String>,
    opening: bool,
}
impl Global for Workbench {}

pub fn init(endpoint: Endpoint, cx: &mut App) {
    cx.set_global(Workbench {
        projects: Vec::new(),
        projects_ready: false,
        endpoint,
        connection: Connection::Connected,
        config: None,
        config_version: 0,
        settings: None,
        settings_view: None,
        project_name: None,
        opening: false,
    });
    cx.on_action(|_: &OpenSettings, cx| show_settings(cx));
    cx.on_window_closed(|cx, id| {
        if cx
            .global::<Workbench>()
            .settings
            .is_some_and(|window| window.window_id() == id)
        {
            cx.update_global::<Workbench, _>(|state, _| state.settings = None);
            cx.update_global::<Workbench, _>(|state, _| state.settings_view = None);
        }
    })
    .detach();
}

pub fn record_poll(connection: Connection, cx: &mut App) {
    if !cx.has_global::<Workbench>() {
        return;
    }
    let current = cx.global::<Workbench>();
    if current.connection == connection {
        return;
    }
    cx.update_global::<Workbench, _>(|state, _| {
        state.connection = connection;
    });
}

pub fn record_poll_for(endpoint: &Endpoint, connection: Connection, cx: &mut App) {
    if cx.has_global::<Workbench>() && cx.global::<Workbench>().endpoint == *endpoint {
        record_poll(connection, cx);
    }
}

pub fn connection_state(succeeded: bool, failures: usize) -> Connection {
    if succeeded || failures < 3 {
        Connection::Connected
    } else {
        Connection::Reconnecting
    }
}

pub fn saved(config: Config, cx: &mut App) {
    cx.update_global::<Workbench, _>(|state, _| {
        state.config = Some(config);
        state.config_version = state.config_version.wrapping_add(1);
    });
}

pub fn show_settings(cx: &mut App) {
    show_settings_page(None, cx);
}

pub fn show_settings_page(page: Option<String>, cx: &mut App) {
    show_settings_filtered(page, None, None, cx);
}

pub fn show_memory(area: String, cx: &mut App) {
    show_settings_filtered(Some("memory".into()), Some(area), None, cx);
}

pub fn show_fixture_settings(options: crate::fixture::Options, cx: &mut App) {
    show_settings_filtered(None, None, Some(options), cx);
}

fn show_settings_filtered(
    page: Option<String>,
    area: Option<String>,
    fixture: Option<crate::fixture::Options>,
    cx: &mut App,
) {
    if cx.global::<Workbench>().project_name.is_none() {
        return;
    }
    if cx.global::<Workbench>().opening {
        return;
    }
    cx.update_global::<Workbench, _>(|state, _| state.opening = true);
    // Opening from a deferred app update avoids borrowing the clicked window.
    cx.defer(move |cx| {
        cx.update_global::<Workbench, _>(|state, _| state.opening = false);
        let state = cx.global::<Workbench>();
        let project = ProjectContext {
            endpoint: state.endpoint.clone(),
            name: state.project_name.clone().unwrap_or_default(),
            connection: state.connection,
        };
        let settings = state.settings_view.clone();
        if let Some(handle) = cx.global::<Workbench>().settings
            && handle
                .update(cx, |_, window, cx| {
                    if let Some(settings) = settings.and_then(|view| view.upgrade()) {
                        settings.update(cx, |view, cx| {
                            view.open_for_project(project, window, cx);
                            if let Some(page) = &page {
                                view.select_launch_page(page, cx);
                            }
                            if let Some(options) = &fixture {
                                view.select_fixture(options, cx);
                            }
                            if let Some(area) = &area {
                                view.open_memory_area(area.clone(), window, cx);
                            }
                        });
                    }
                    window.activate_window();
                })
                .is_ok()
        {
            return;
        }
        let endpoint = cx.global::<Workbench>().endpoint.clone();
        let mut options = gpui_cn::TitleBar::window_options(cx);
        if let Some(titlebar) = &mut options.titlebar {
            titlebar.title = Some("Settings".into());
            titlebar.traffic_light_position = Some(traffic_light_position());
        }
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
            cx,
        )));
        options.window_min_size = Some(size(px(720.), px(560.)));
        match gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let mut settings = Settings::new(endpoint, window, cx);
                if let Some(page) = page {
                    settings.select_launch_page(&page, cx);
                }
                if let Some(options) = fixture {
                    settings.select_fixture(&options, cx);
                }
                if let Some(area) = area {
                    settings.open_memory_area(area, window, cx);
                }
                settings
            })
        }) {
            Ok((handle, view)) => cx.update_global::<Workbench, _>(|state, _| {
                state.settings = Some(handle);
                state.settings_view = Some(view.downgrade());
            }),
            Err(error) => eprintln!("Settings window: {error}"),
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectContext {
    pub name: String,
    pub endpoint: Endpoint,
    pub connection: Connection,
}

pub fn projects(projects: Vec<ProjectContext>, cx: &mut App) {
    if !cx.global::<Workbench>().projects_ready || cx.global::<Workbench>().projects != projects {
        cx.update_global::<Workbench, _>(|state, _| {
            state.projects = projects;
            state.projects_ready = true;
        });
    }
}

pub fn selected(project: Option<ProjectContext>, cx: &mut App) {
    cx.update_global::<Workbench, _>(|state, _| {
        state.project_name = project.as_ref().map(|project| project.name.clone());
        state.connection = project
            .as_ref()
            .map_or(Connection::Stopped, |project| project.connection);
        if let Some(project) = project {
            state.endpoint = project.endpoint;
        }
        state.config = None;
        state.config_version = state.config_version.wrapping_add(1);
    });
}

pub fn switch_project(
    project: Option<ProjectContext>,
    done: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    let _ = project;
    done(cx);
}

pub fn cancel_switch_to(endpoint: &Endpoint, cx: &mut App) {
    if let Some(settings) = cx
        .global::<Workbench>()
        .settings_view
        .as_ref()
        .and_then(WeakEntity::upgrade)
    {
        settings.update(cx, |view, cx| view.cancel_switch_to(endpoint, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn transient_failures_stay_quiet_and_reconnecting_uses_amber_ink() {
        assert_eq!(connection_state(true, 0), Connection::Connected);
        assert_eq!(connection_state(false, 1), Connection::Connected);
        assert_eq!(connection_state(false, 2), Connection::Connected);
        assert_eq!(connection_state(false, 3), Connection::Reconnecting);
        assert_eq!(connection_state(true, 4), Connection::Connected);
        assert_eq!(Connection::Connected.color(), GREEN);
        assert_eq!(Connection::Reconnecting.color(), AMBER);
        assert_eq!(Connection::Stopped.color(), RED);
    }

    #[test]
    fn disconnected_title_states_use_the_existing_warning_triangle() {
        use gpui_kit::assets::IconName;
        for (connection, color, label) in [
            (Connection::Stopped, RED, "Server stopped"),
            (Connection::Reconnecting, AMBER, "Reconnecting…"),
        ] {
            assert_eq!(connection.warning_icon(), Some(IconName::TriangleAlert));
            assert_eq!(connection.color(), color);
            assert_eq!(connection.label(), label);
        }
        assert_eq!(Connection::Connected.warning_icon(), None);
        assert_eq!(Connection::Connected.color(), GREEN);
        assert_eq!(Connection::Connected.label(), "Connected");
    }

    #[test]
    fn lease_state_overrides_poll_health_and_stopped_is_red() {
        use crate::daemon::ServerConnection;
        for polls_failing in [false, true] {
            assert_eq!(
                Connection::from_server(Some(ServerConnection::Stopped), polls_failing),
                Connection::Stopped
            );
            assert_eq!(
                Connection::from_server(Some(ServerConnection::Reconnecting), polls_failing),
                Connection::Reconnecting
            );
        }
        assert_eq!(
            Connection::from_server(Some(ServerConnection::Connected), false),
            Connection::Connected
        );
        assert_eq!(
            Connection::from_server(Some(ServerConnection::Connected), true),
            Connection::Reconnecting,
            "a held lease does not hide a failing project poll"
        );
        assert_eq!(Connection::from_server(None, false), Connection::Connected);
        assert_eq!(
            Connection::from_server(None, true),
            Connection::Reconnecting
        );
        assert_eq!(Connection::Stopped.label(), "Server stopped");
        assert_eq!(Connection::Stopped.badge(), Some(RED));
        assert_eq!(Connection::Reconnecting.badge(), None);
        assert_eq!(Connection::Connected.badge(), None);
        assert_eq!(
            Connection::Stopped.data_opacity(),
            Connection::STALE_OPACITY
        );
        assert_eq!(Connection::Reconnecting.data_opacity(), 1.);
        assert_eq!(Connection::Connected.data_opacity(), 1.);
    }

    #[test]
    fn settings_shortcut_reaches_the_app_from_terminal_and_input_focus() {
        let mut keymap = Keymap::default();
        keymap.add_bindings(crate::menu_bar::bindings());
        for context in ["Terminal", "Input", "TreadleSettings"] {
            let (actions, pending) = keymap.bindings_for_input(
                &[Keystroke::parse("cmd-,").unwrap()],
                &[KeyContext::parse(context).unwrap()],
            );
            assert!(!pending);
            assert_eq!(actions.len(), 1);
            assert!(actions[0].action().partial_eq(&OpenSettings));
        }
        for (context, action) in [
            ("TreadleSettings", &CloseSettings as &dyn Action),
            ("Terminal", &crate::ui::CloseTab as &dyn Action),
        ] {
            let (bindings, _) = keymap.bindings_for_input(
                &[Keystroke::parse("cmd-w").unwrap()],
                &[KeyContext::parse(context).unwrap()],
            );
            assert!(bindings[0].action().partial_eq(action));
        }
    }
}
