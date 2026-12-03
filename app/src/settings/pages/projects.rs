use super::*;
use crate::workbench::Connection;
use std::time::Duration;
#[cfg(test)]
#[path = "projects/tests.rs"]
mod ui_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn info(busy_agents: usize) -> ServerInfo {
        serde_json::from_value(serde_json::json!({
            "pid": 1234, "build_id": crate::build_id::BUILD_ID,
            "started_at": 1, "socket": "/fixture/run/server.sock",
            "lease_state": "connected", "busy_agents": busy_agents,
        }))
        .unwrap()
    }

    #[test]
    fn old_builds_and_failures_are_reported_and_failures_never_allow_restart() {
        let mut projects = Projects {
            info: Some(info(0)),
            reachable: true,
            ..Default::default()
        };
        assert!(!projects.info.as_ref().unwrap().old_build());
        projects.info.as_mut().unwrap().build_id = "old-build".into();
        assert!(projects.info.as_ref().unwrap().old_build());
        projects.reachable = false;
        projects.error = Some("connection refused".into());
        assert!(!projects.restart_enabled());
        let detail = info(0).detail();
        assert!(detail.contains("/fixture/run/server.sock · pid 1234"));
        assert!(
            detail.contains(
                crate::build_id::BUILD_ID
                    .split_once('+')
                    .unwrap()
                    .1
                    .get(..8)
                    .unwrap()
            )
        );
    }

    #[test]
    fn restart_requires_a_verified_idle_machine() {
        for count in [0, 1, 3] {
            let projects = Projects {
                info: Some(info(count)),
                reachable: true,
                ..Default::default()
            };
            assert_eq!(projects.restart_enabled(), count == 0);
            assert_eq!(
                projects.restart_tooltip(),
                if count == 0 {
                    "Restart server"
                } else {
                    "Agents are working"
                }
            );
        }
        assert!(!Projects::default().restart_enabled());
    }

    #[test]
    fn stopped_offers_start_server_and_connected_keeps_the_idle_restart_rule() {
        let idle = Projects {
            info: Some(info(0)),
            reachable: true,
            ..Default::default()
        };
        let busy = Projects {
            info: Some(info(2)),
            reachable: true,
            ..Default::default()
        };
        let stopped = idle.server_button(Connection::Stopped, false);
        assert_eq!(
            (
                stopped.id,
                stopped.label,
                stopped.operation,
                stopped.enabled
            ),
            ("start-server", "Start server", "start", true)
        );
        assert!(
            Projects::default()
                .server_button(Connection::Stopped, false)
                .enabled,
            "Start server never needs the unreachable server's facts"
        );
        assert!(!idle.server_button(Connection::Stopped, true).enabled);
        assert_eq!(
            idle.server_button(Connection::Stopped, true).tooltip,
            "Starting server…"
        );
        let restart = idle.server_button(Connection::Connected, false);
        assert_eq!(
            (
                restart.id,
                restart.label,
                restart.operation,
                restart.enabled
            ),
            ("restart-server", "Restart server", "restart", true)
        );
        assert!(!busy.server_button(Connection::Connected, false).enabled);
        let reconnecting = idle.server_button(Connection::Reconnecting, false);
        assert_eq!(reconnecting.operation, "restart");
        assert!(!reconnecting.enabled);
        assert_eq!(reconnecting.tooltip, "Reconnecting to the server");
    }
}

#[derive(Clone, Debug, Deserialize)]
struct ServerInfo {
    pid: u32,
    build_id: String,
    started_at: u64,
    socket: PathBuf,
    busy_agents: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct Tenant {
    id: String,
    name: String,
    repo: PathBuf,
    busy_agents: usize,
    state: ProjectState,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProjectState {
    Open,
    Working,
    NeedsYou,
}

impl Tenant {
    fn label(&self) -> String {
        match self.state {
            ProjectState::Open => "Open".into(),
            ProjectState::Working => format!("{} working", self.busy_agents),
            ProjectState::NeedsYou => "Needs you".into(),
        }
    }

    fn confirmation(&self) -> Option<String> {
        crate::workspaces::project_close_warning(&self.name, self.busy_agents)
    }
}

#[derive(Deserialize)]
struct Tenants {
    projects: Vec<Tenant>,
}

impl ServerInfo {
    fn old_build(&self) -> bool {
        self.build_id != crate::build_id::BUILD_ID
    }

    fn detail(&self) -> String {
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let seconds = now.saturating_sub(self.started_at) / 1000;
        let uptime = if seconds >= 3600 {
            format!("{}h {}m", seconds / 3600, seconds % 3600 / 60)
        } else if seconds >= 60 {
            format!("{}m", seconds / 60)
        } else {
            format!("{seconds}s")
        };
        format!(
            "{} · pid {} · {} · {uptime}",
            self.socket.display(),
            self.pid,
            self.build_id
                .split_once('+')
                .map_or(self.build_id.as_str(), |(_, sha)| sha)
                .chars()
                .take(8)
                .collect::<String>()
        )
    }
}

#[derive(Default)]
pub(in crate::settings) struct Projects {
    endpoint: Option<Endpoint>,
    info: Option<ServerInfo>,
    reachable: bool,
    error: Option<String>,
    poll: Option<Task<()>>,
    tenants: Vec<Tenant>,
    project_error: Option<String>,
    loaded: bool,
}

/// The machine server row's one button, from the shared connection state.
pub(in crate::settings) struct ServerButton {
    pub id: &'static str,
    pub label: &'static str,
    pub operation: &'static str,
    pub enabled: bool,
    pub tooltip: String,
}

impl Projects {
    /// Stopped offers Start server; Connected keeps the idle-only Restart.
    pub(in crate::settings) fn server_button(
        &self,
        connection: Connection,
        starting: bool,
    ) -> ServerButton {
        match connection {
            Connection::Stopped => ServerButton {
                id: "start-server",
                label: "Start server",
                operation: "start",
                enabled: !starting,
                tooltip: if starting {
                    "Starting server…"
                } else {
                    "Start the machine server and reattach every open project"
                }
                .into(),
            },
            Connection::Connected => ServerButton {
                id: "restart-server",
                label: "Restart server",
                operation: "restart",
                enabled: self.restart_enabled(),
                tooltip: self.restart_tooltip(),
            },
            Connection::Reconnecting => ServerButton {
                id: "restart-server",
                label: "Restart server",
                operation: "restart",
                enabled: false,
                tooltip: "Reconnecting to the server".into(),
            },
        }
    }

    fn restart_enabled(&self) -> bool {
        self.reachable && self.info.as_ref().is_some_and(|info| info.busy_agents == 0)
    }

    fn restart_tooltip(&self) -> String {
        restart_hint(
            self.info
                .as_ref()
                .filter(|_| self.reachable)
                .map(|info| info.busy_agents),
        )
        .into()
    }

    fn watch(&mut self, endpoint: Endpoint, cx: &mut Context<Self>) {
        let endpoint = endpoint.machine();
        if self.endpoint.as_ref() == Some(&endpoint) {
            return;
        }
        self.endpoint = Some(endpoint.clone());
        self.info = None;
        self.error = None;
        self.reachable = false;
        self.loaded = false;
        self.tenants.clear();
        self.project_error = None;
        self.poll = Some(cx.spawn(async move |view, cx| {
            loop {
                let endpoint = endpoint.clone();
                let result = background(move || {
                    Ok((
                        daemon::request_json::<ServerInfo>(&endpoint, "GET", "/api/server", None),
                        daemon::request_json::<Tenants>(&endpoint, "GET", "/api/projects", None),
                    ))
                })
                .recv()
                .await;
                if view
                    .update(cx, |view, cx| {
                        match result {
                            Ok(Ok((Ok(info), tenants))) => {
                                view.info = Some(info);
                                view.reachable = true;
                                view.error = None;
                                match tenants {
                                    Ok(tenants) => {
                                        view.tenants = tenants.projects;
                                        view.project_error = None;
                                    }
                                    Err(_) => {
                                        view.tenants.clear();
                                        view.project_error =
                                            Some("Couldn't load projects. Retrying…".into());
                                    }
                                }
                            }
                            _ => {
                                view.reachable = false;
                                view.error = Some("Couldn't reach the server. Retrying…".into());
                                view.tenants.clear();
                            }
                        }
                        view.loaded = true;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }
}

pub(in crate::settings) fn restart_hint(busy: Option<usize>) -> &'static str {
    match busy {
        Some(n) if n > 0 => "Agents are working",
        Some(_) => "Restart server",
        None => "Server unreachable",
    }
}

fn middle_text(id: &str, text: String) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    let split = text.char_indices().rev().nth(27).map_or(0, |(at, _)| at);
    let (start, end) = text.split_at(split);
    div()
        .id(SharedString::from(id.to_owned()))
        .role(AccessibleRole::Label)
        .aria_label(text.clone())
        .test_support()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .text_size(px(SMALL_TEXT))
        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
        .text_color(rgb(MUTED))
        .child(
            div()
                .min_w_0()
                .flex_shrink(1.)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(start.to_owned()),
        )
        .child(div().flex_none().whitespace_nowrap().child(end.to_owned()))
}

pub(super) fn compact_row(
    id: &str,
    title: &str,
    tags: Div,
    detail: String,
    controls: impl IntoElement,
) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    div()
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .role(AccessibleRole::Group)
        .aria_label(title.to_owned())
        .w_full()
        .min_w_0()
        .min_h(px(SETTINGS_ROW_MIN_HEIGHT))
        .py(px(SETTINGS_ROW_PADDING))
        .flex()
        .items_center()
        .gap(px(SETTINGS_ROW_CONTROL_GAP))
        .border_b_1()
        .border_color(rgb(GUIDE))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(SETTINGS_ROW_DESCRIPTION_GAP))
                .child(
                    row_text()
                        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(title.to_owned()),
                        )
                        .child(tags.flex_none()),
                )
                .child(middle_text(&format!("{id}-detail"), detail)),
        )
        .child(div().flex_none().child(controls))
}

fn state_tag(
    id: String,
    label: String,
    color: u32,
) -> gpui_kit::base::ObservedElement<Stateful<Div>> {
    row_text()
        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
        .text_size(px(SMALL_TEXT))
        .child(label.clone())
        .id(SharedString::from(id))
        .role(AccessibleRole::Label)
        .aria_label(label)
        .text_color(rgb(color))
        .test_support()
}

fn manage(endpoint: String, operation: &str, cx: &mut App) {
    cx.dispatch_action(&crate::workbench::ManageProject {
        endpoint,
        operation: operation.into(),
    });
}

fn icon_action(id: String, icon: IconName, label: String, hint: &'static str) -> Button {
    Button::new(SharedString::from(id))
        .ghost()
        .h(px(ROW))
        .w(px(ROW))
        .icon(Icon::from(icon).size(px(ICON)))
        .accessibility_label(label.clone())
        .tooltip(hint)
}

impl Settings {
    pub(super) fn config_button(&self) -> Button {
        let owner = self.owner.clone();
        Button::new("edit-config-json")
            .outline()
            .h(px(ROW))
            .text_size(px(UI_TEXT))
            .label("Edit config.json")
            .accessibility_label(format!(
                "Edit {} in the default editor",
                self.config_path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| "config.json".into())
            ))
            .disabled(self.config_path().is_err())
            .on_click(move |_, _, cx| {
                let _ = owner.update(cx, |view, cx| view.edit_config(cx));
            })
    }

    pub(super) fn file_settings(&self) -> Vec<(String, String, String)> {
        let mut rows = vec![
            (
                "hibernate_root".into(),
                "Hibernate root".into(),
                String::new(),
            ),
            (
                "restore_limit".into(),
                "Restore limit".into(),
                String::new(),
            ),
        ];
        rows.extend(
            self.draft
                .scoped(self.app_scope)
                .extra
                .keys()
                .map(|key| (key.clone(), "Advanced settings".into(), String::new())),
        );
        rows
    }

    fn global_config_path(&self) -> Result<PathBuf, String> {
        if let Some(layers) = &self.draft.layers {
            return Ok(layers.global_path.clone());
        }
        if let Some(home) = std::env::var_os("TREADLE_HOME") {
            return Ok(PathBuf::from(home).join("config.json"));
        }
        settings_config_path(
            true,
            None,
            std::env::var_os("HOME").as_deref().map(Path::new),
        )
    }

    fn open_project_file(&mut self, path: PathBuf, reveal: bool, cx: &mut Context<Self>) {
        self.row_errors.remove("project-actions");
        if reveal {
            cx.reveal_path(&path);
            cx.notify();
            return;
        }
        let result = background(move || {
            prepare_app_config(&path)?;
            crate::file_viewer::path_actions::open_editor(&path)
        });
        cx.spawn(async move |view, cx| {
            if let Ok(Err(error)) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.row_errors.insert("project-actions".into(), error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn config_rows(&self, cx: &mut Context<Self>) -> Div {
        let path = self.global_config_path();
        let detail = path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|error| error.clone());
        let title = self
            .file_settings()
            .into_iter()
            .find_map(|(key, title, about)| {
                (!self.query.trim().is_empty()
                    && search::Entry::new(
                        Page::Projects,
                        "GLOBAL CONFIG",
                        "config-file",
                        &title,
                        &about,
                    )
                    .with_keywords(&key)
                    .score(&self.query)
                    .is_some())
                .then_some(title)
            })
            .unwrap_or_else(|| "Global config".into());
        div().child(self.section("GLOBAL CONFIG")).child(
            compact_row(
                "config-file",
                &title,
                div(),
                detail,
                Button::new("open-global-config")
                    .outline()
                    .h(px(ROW))
                    .text_size(px(UI_TEXT))
                    .label("Open")
                    .accessibility_label("Open global config.json in the default editor")
                    .disabled(path.is_err())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Ok(path) = &path {
                            view.open_project_file(path.clone(), false, cx);
                        }
                    })),
            )
            .when(!self.row_matches("config-file"), |row| row.hidden()),
        )
    }

    fn request_close_project(
        &mut self,
        tenant: Tenant,
        endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(message) = tenant.confirmation() {
            let answer = window.prompt(
                PromptLevel::Warning,
                &message,
                None,
                &["Cancel", "Close project"],
                cx,
            );
            cx.spawn(async move |_, cx| {
                if answer.await == Ok(1) {
                    let _ = cx.update(|cx| manage(endpoint.url(), "close", cx));
                }
            })
            .detach();
        } else {
            manage(endpoint.url(), "close", cx);
        }
    }

    /// The OPEN PROJECTS ⚠: the projects that failed to load, or a project
    /// action that failed.
    fn open_projects_error(&self, cx: &App) -> Option<crate::ui::kit::ErrorMark> {
        let projects = self.projects.read(cx);
        let text = [
            projects.error.as_deref(),
            projects.project_error.as_deref(),
            self.row_errors.get("project-actions").map(String::as_str),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        (!text.is_empty()).then(|| error_mark("project-actions-error", text))
    }

    fn tenant_rows(&self, cx: &mut Context<Self>) -> Div {
        let projects = self.projects.read(cx);
        let order = &cx.global::<crate::workbench::Workbench>().projects;
        let mut tenants: Vec<_> = projects
            .tenants
            .iter()
            .filter(|tenant| !crate::folder_project::is_scratch(&tenant.repo))
            .collect();
        tenants.sort_by_key(|tenant| {
            order
                .iter()
                .position(|project| project.endpoint.project_id() == Some(tenant.id.as_str()))
                .unwrap_or(usize::MAX)
        });
        let mut rows = div().child(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .mt(px(SETTINGS_SECTION_SPACE))
                .mb(px(SETTINGS_SECTION_BODY_GAP))
                .pb(px(SETTINGS_SECTION_RULE_GAP))
                .border_b_1()
                .border_color(rgb(GUIDE))
                .child(
                    self.section_with_error("OPEN PROJECTS", self.open_projects_error(cx))
                        .flex_1()
                        .mt_0()
                        .mb_0()
                        .pb_0()
                        .border_b_0(),
                )
                .child(
                    Button::new("settings-open-folder")
                        .outline()
                        .h(px(ROW))
                        .text_size(px(UI_TEXT))
                        .label("Open folder…")
                        .accessibility_label("Open folder…")
                        .on_click(|_, _, cx| manage(String::new(), "open", cx)),
                ),
        );
        let no_projects = tenants.is_empty();
        for tenant in tenants {
            let endpoint = self.endpoint.machine().project(tenant.id.clone());
            let config = tenant.repo.join(".treadle/config.json");
            let repo = tenant.repo.clone();
            let close = tenant.clone();
            let controls = div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    icon_action(
                        format!("project-{}-config", tenant.id),
                        IconName::Settings,
                        format!("Open config for {}", tenant.name),
                        "Open config",
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_project_file(config.clone(), false, cx)
                    })),
                )
                .child(
                    icon_action(
                        format!("project-{}-reveal", tenant.id),
                        IconName::FolderOpen,
                        format!("Reveal {} in Finder", tenant.name),
                        "Reveal in Finder",
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_project_file(repo.clone(), true, cx)
                    })),
                )
                .child(
                    icon_action(
                        format!("project-{}-close", tenant.id),
                        IconName::X,
                        format!("Close {}", tenant.name),
                        "Close project",
                    )
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.request_close_project(close.clone(), endpoint.clone(), window, cx)
                    })),
                );
            rows = rows.child(compact_row(
                &format!("project-{}", tenant.id),
                &tenant.name,
                div().child(state_tag(
                    format!("project-{}-state", tenant.id),
                    tenant.label(),
                    if matches!(tenant.state, ProjectState::NeedsYou) {
                        AMBER
                    } else {
                        MUTED
                    },
                )),
                tenant.repo.display().to_string(),
                controls,
            ));
        }
        // A failed load shows its ⚠ after the heading, and no line here.
        let failed = projects.error.is_some() || projects.project_error.is_some();
        if no_projects && !(projects.loaded && failed) {
            rows = rows.child(
                metadata(if !projects.loaded {
                    "Loading projects…"
                } else {
                    "No open projects"
                })
                .py(px(SPACE_2)),
            );
        }
        rows.when(!self.row_matches("open-projects"), |rows| rows.hidden())
    }

    fn lifecycle_toggle(
        &self,
        key: &'static str,
        label: &'static str,
        checked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.setting_row(
            key,
            label,
            "App setting",
            Switch::new(key)
                .checked(checked)
                .accessibility_label(label)
                .on_change(cx.listener(move |view, checked, _, cx| {
                    let mut preferences = crate::app_lifecycle::Preferences::load();
                    match key {
                        "confirm-quit" => preferences.confirm_quit = *checked,
                        _ => preferences.resume_working = *checked,
                    }
                    match preferences.save() {
                        Ok(()) => {
                            view.row_errors.remove(key);
                        }
                        Err(error) => {
                            view.row_errors.insert(key.into(), error);
                        }
                    }
                    cx.notify();
                })),
        )
    }

    /// The selected project's connection, which reads the shared machine
    /// server state, so this row agrees with the sidebar and status bar.
    fn server_connection(&self, cx: &App) -> Connection {
        let workbench = cx.global::<crate::workbench::Workbench>();
        workbench
            .projects
            .iter()
            .find(|project| project.endpoint == self.endpoint)
            .map(|project| project.connection)
            .unwrap_or(workbench.connection)
    }

    pub(super) fn projects_page(&self, cx: &mut Context<Self>) -> Div {
        self.projects
            .update(cx, |view, cx| view.watch(self.endpoint.clone(), cx));
        let connection = self.server_connection(cx);
        let starting = daemon::server_status(&self.endpoint).is_some_and(|server| server.starting);
        let projects = self.projects.read(cx);
        let endpoint = self.endpoint.url();
        let button = projects.server_button(connection, starting);
        let operation = button.operation;
        let tags = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(state_tag(
                "server-state".into(),
                connection.label().into(),
                connection.color(),
            ))
            .when(
                projects.info.as_ref().is_some_and(ServerInfo::old_build),
                |tags| tags.child(metadata("Old build").text_color(rgb(AMBER))),
            );
        div()
            .child(self.section("MACHINE SERVER"))
            .child(
                compact_row(
                    "server-row",
                    "Treadle server",
                    tags,
                    projects
                        .info
                        .as_ref()
                        .map(ServerInfo::detail)
                        .unwrap_or_else(|| self.endpoint.machine().url()),
                    Button::new(button.id)
                        .outline()
                        .h(px(ROW))
                        .text_size(px(UI_TEXT))
                        .label(button.label)
                        .accessibility_label(button.label)
                        .disabled(!button.enabled)
                        .tooltip(button.tooltip)
                        .on_click(move |_, _, cx| manage(endpoint.clone(), operation, cx)),
                )
                .when(!self.row_matches("server-row"), |row| row.hidden())
                .anchor_scroll(self.row_anchors.get("Projects/server-row").cloned()),
            )
            .child(self.tenant_rows(cx))
            .child(self.config_rows(cx))
            .child(self.section("WHEN TREADLE QUITS"))
            .child(self.lifecycle_toggle(
                "confirm-quit",
                "Confirm quit while agents work",
                crate::app_lifecycle::Preferences::load().confirm_quit,
                cx,
            ))
            .child(self.lifecycle_toggle(
                "resume-working",
                "Resume working agents on launch",
                crate::app_lifecycle::Preferences::load().resume_working,
                cx,
            ))
            .child(self.setting_row_labelled(
                "lease-grace",
                "Server idle timeout",
                "Stop the server after the app is gone and nothing is running for this many seconds. Default: 600 (10 minutes).",
                number::field(
                    "lease-grace",
                    &self.lease_grace,
                    "Server idle timeout",
                    false,
                ),
                Some(&self.lease_grace),
            ))
    }
}
