//! Session monitoring and its status-bar-mounted center/right overlay.

use crate::{
    daemon::{self, Endpoint, Process, ShellInfo, State, TaskInfo, Totals},
    notifications::{self, Notifications},
    relative_time::relative,
    settings::{self, Config},
    theme::*,
};
use gpui_cn::{Button, ContextMenu, DropdownMenu, Icon, MenuEntry, MenuState, TooltipExt as _};
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, Selectable as _},
    prelude::FluentBuilder as _,
    *,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CONTROL_WIDTH: f32 = ROW * 4.;
const ACTION_WIDTH: f32 = CONTROL * 4.;
mod projects;
mod usage;
pub use projects::{Closed as SessionsClosed, Sessions};

fn hibernate_confirmation(
    button: Button,
    names: Vec<String>,
    open: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_change = std::rc::Rc::new(on_change);
    let dismiss = on_change.clone();
    let on_confirm = std::rc::Rc::new(on_confirm);
    gpui_kit::base::Popover::new("hibernate-confirmation")
        .open(open)
        .offset(px(SPACE_1))
        .trigger_with(move |_, _, _| button.into_any_element())
        .on_open_change(move |open, window, cx| on_change(*open, window, cx))
        .content(move |_, _, _| {
            let cancel = dismiss.clone();
            let confirm = on_confirm.clone();
            div()
                .w(px(360.))
                .p(px(SPACE_3))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(ROW_RADIUS))
                .text_color(rgb(TEXT))
                .text_size(px(SMALL_TEXT))
                .flex()
                .flex_col()
                .gap(px(SPACE_3))
                .child(
                    div()
                        .id("hibernate-message")
                        .test_support()
                        .role(Role::Label)
                        .aria_label("Hibernate these agents?")
                        .child("Hibernate these agents?"),
                )
                .child(
                    div()
                        .id("hibernate-targets")
                        .max_h(px(ROW * 6.))
                        .overflow_y_scroll()
                        .children(names.iter().map(|name| {
                            div()
                                .text_color(rgb(MUTED))
                                .child(crate::short_text::clip(name, crate::short_text::Limit::Row))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(SPACE_2))
                        .child(
                            Button::new("hibernate-cancel")
                                .ghost()
                                .label("Cancel")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| cancel(false, window, cx)),
                        )
                        .child(
                            Button::new("hibernate-confirm")
                                .primary()
                                .label("Hibernate")
                                .h(px(ROW))
                                .disabled(names.is_empty())
                                .on_click(move |_, window, cx| confirm(window, cx)),
                        ),
                )
        })
        .into_any_element()
}

#[cfg(test)]
mod confirmation_tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{base::Root, test::TestWindowExt as _};

    struct Host {
        open: bool,
        confirmed: usize,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let owner = cx.weak_entity();
            let confirm = owner.clone();
            hibernate_confirmation(
                Button::new("test-hibernate").label("Hibernate finished"),
                vec!["Tooltips".into()],
                self.open,
                move |open, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.open = open;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = confirm.update(cx, |view, cx| {
                        view.confirmed += 1;
                        view.open = false;
                        cx.notify();
                    });
                },
            )
        }
    }

    #[gpui_kit::test]
    fn hibernate_lists_targets_and_requires_confirmation(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let mut host = None;
        let window = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            let view = cx.new(|_| Host {
                open: false,
                confirmed: 0,
            });
            host = Some(view.clone());
            Root::new(view, window, cx)
        });
        let host = host.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("test-hibernate", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("hibernate-message").label(),
                Some("Hibernate these agents?")
            );
            assert_eq!(host.read(cx).confirmed, 0);
            window.click("hibernate-cancel", cx);
            window.render_frame(cx);
            assert_eq!(host.read(cx).confirmed, 0);
            assert!(!host.read(cx).open);
            window.click("test-hibernate", cx);
            window.render_frame(cx);
            window.click("hibernate-confirm", cx);
            window.render_frame(cx);
            assert_eq!(host.read(cx).confirmed, 1);
            assert!(!host.read(cx).open);
        })
        .unwrap();
    }
}

#[derive(Clone, Deserialize)]
struct Snapshot {
    #[serde(flatten)]
    state: State,
    #[serde(default)]
    totals: Totals,
}

fn page_bounds(viewport: Size<Pixels>, left: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(px(left), px(TITLE_HEIGHT)),
        size(
            (viewport.width - px(left)).max(px(0.)),
            (viewport.height - px(TITLE_HEIGHT + STATUS_HEIGHT)).max(px(0.)),
        ),
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    NeedsYou,
    Stuck,
    Finished,
    Hibernated,
    Merged,
}
impl Filter {
    fn matches(self, task: &TaskInfo) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => !task.settled && task.workspace_status.needs_you(),
            Self::Stuck => task.workspace_status.key == "stuck",
            Self::Finished => matches!(
                task.workspace_status.key.as_str(),
                "done" | "ready" | "merged" | "settled" | "exited"
            ),
            Self::Hibernated => task.workspace_status.key == "hibernated",
            Self::Merged => crate::workspaces::merged_workspace(task),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Hibernate,
    Wake,
    Interrupt,
    Stop,
    Settle,
}
impl Action {
    fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Hibernate => "hibernate",
            Self::Wake => "wake",
            Self::Interrupt => "interrupt",
            Self::Stop => "stop",
            Self::Settle => "settle",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Hibernate => "Hibernate",
            Self::Wake => "Wake",
            Self::Interrupt => "Interrupt",
            Self::Stop => "Stop agent",
            Self::Settle => "Settle",
        }
    }
}

fn activity(task: &TaskInfo) -> &str {
    task.activity_status.as_deref().unwrap_or(&task.status)
}
fn live(task: &TaskInfo) -> bool {
    task.agent_running()
}
fn finished_targets(state: &State) -> Vec<&TaskInfo> {
    state
        .tasks
        .iter()
        .filter(|task| finished_idle(task))
        .collect()
}

fn finished_idle(task: &TaskInfo) -> bool {
    task.id != "root" && task.status == "done" && activity(task) == "idle" && task.can_hibernate()
}
fn actions(task: &TaskInfo, shell: bool) -> Vec<Action> {
    if shell {
        return vec![Action::Open, Action::Stop];
    }
    let mut actions = vec![Action::Open];
    if task.can_hibernate() {
        actions.push(Action::Hibernate);
    }
    if task.can_wake() {
        actions.push(Action::Wake);
    }
    if activity(task) == "stuck" && live(task) {
        actions.push(Action::Interrupt);
    }
    if live(task) {
        actions.push(Action::Stop);
    }
    if task.can_settle() {
        actions.push(Action::Settle);
    }
    actions
}

fn status_rank(task: &TaskInfo) -> u8 {
    if task.workspace_status.needs_you() && task.workspace_status.key != "stuck" {
        return 0;
    }
    match task.workspace_status.key.as_str() {
        "waiting" => 0,
        "stuck" => 1,
        "working" => 2,
        "starting" => 3,
        "idle" => 4,
        "hibernated" => 5,
        "done" => 6,
        "exited" => 7,
        _ => 8,
    }
}
fn has_agent_session(task: &TaskInfo) -> bool {
    task.dispatched_at.is_some()
        || task.session.is_some()
        || task.has_agent_terminal()
        || task.status == "starting"
}

fn sorted_tasks(state: &State, filter: Filter) -> Vec<&TaskInfo> {
    let mut tasks: Vec<_> = state
        .workspaces()
        .filter(|task| has_agent_session(task) || !task.shells.is_empty())
        .filter(|task| filter.matches(task))
        .collect();
    tasks.sort_by(|a, b| {
        if filter == Filter::NeedsYou {
            return a
                .need_since
                .unwrap_or(u64::MAX)
                .cmp(&b.need_since.unwrap_or(u64::MAX))
                .then_with(|| a.id.cmp(&b.id));
        }
        status_rank(a)
            .cmp(&status_rank(b))
            .then_with(|| a.last_progress_at.cmp(&b.last_progress_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    tasks
}

pub struct OpenWorkspace(pub String);
impl EventEmitter<OpenWorkspace> for Panels {}

pub struct Panels {
    endpoint: Endpoint,
    opened: bool,
    snapshot: Option<Snapshot>,
    error: Option<String>,
    command_error: Option<String>,
    filter: Filter,
    notify: Config,
    notify_loaded: bool,
    review_enabled: bool,
    config_version: u64,
    notifications: Notifications,
    notification_window: AnyWindowHandle,
    notification_timer: Option<Task<()>>,
    menus: HashMap<String, (Entity<MenuState>, Entity<MenuState>)>,
    pending: bool,
    bulk_confirm: Option<Vec<(String, String)>>,
    memory_open: bool,
    memory_focus: FocusHandle,
    settle_warning: Option<(String, usize)>,
    projects_open: bool,
    projects_width: f32,
    selected: String,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _poll: Task<()>,
}

impl Panels {
    pub fn new(endpoint: Endpoint, window: &mut Window, cx: &mut Context<Self>) -> Self {
        notifications::activity::init(cx);
        cx.observe_global::<notifications::activity::Views>(|_, cx| {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |view, cx| view.notify_snapshot(None, cx));
            });
        })
        .detach();
        cx.observe_window_activation(window, |_, _, cx| {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |view, cx| view.notify_snapshot(None, cx));
            });
        })
        .detach();
        cx.observe_global::<crate::workbench::Workbench>(|view, cx| {
            let state = cx.global::<crate::workbench::Workbench>();
            if state.endpoint != view.endpoint {
                return;
            }
            if view.config_version != state.config_version {
                view.config_version = state.config_version;
                if let Some(config) = &state.config {
                    view.review_enabled = config.review.enabled;
                    view.notify = config.clone();
                    view.notify_loaded = true;
                    let view = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |view, cx| view.notify_snapshot(None, cx));
                    });
                }
                cx.notify();
            }
        })
        .detach();
        let updates = poll(endpoint.clone());
        let poll = cx.spawn(async move |view, cx| {
            while let Ok((update, config)) = updates.recv().await {
                if view
                    .update(cx, |view, cx| {
                        if let Some(config) = config {
                            view.review_enabled = config.review.enabled;
                            view.notify = config.settings;
                            view.notify_loaded = true;
                        }
                        let reconnecting = update.reconnecting;
                        match update.result {
                            Ok(snapshot) => {
                                for task in snapshot.state.workspaces() {
                                    for id in std::iter::once(&task.id)
                                        .chain(task.shells.iter().map(|shell| &shell.id))
                                    {
                                        view.menus.entry(id.clone()).or_insert_with(|| {
                                            (cx.new(MenuState::new), cx.new(MenuState::new))
                                        });
                                    }
                                }
                                view.menus.retain(|id, _| {
                                    snapshot.state.workspaces().any(|task| {
                                        &task.id == id || task.shells.iter().any(|s| &s.id == id)
                                    })
                                });
                                view.snapshot = Some(snapshot);
                                view.notify_snapshot(None, cx);
                                view.error = None;
                            }
                            Err(message) => {
                                view.error = daemon::poll_error(
                                    message,
                                    reconnecting,
                                    view.snapshot.is_some(),
                                )
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            endpoint,
            opened: false,
            snapshot: None,
            error: None,
            command_error: None,
            filter: Filter::All,
            notify: Config::default(),
            notify_loaded: false,
            review_enabled: false,
            config_version: 0,
            notifications: Notifications::default(),
            notification_window: window.window_handle(),
            notification_timer: None,
            menus: HashMap::new(),
            pending: false,
            bulk_confirm: None,
            memory_open: false,
            memory_focus: cx.focus_handle(),
            settle_warning: None,
            projects_open: true,
            projects_width: PROJECT_WIDTH,
            selected: "root".into(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _poll: poll,
        }
    }

    fn notify_snapshot(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.notify_loaded) else {
            return;
        };
        let now = Instant::now();
        let activity = notifications::activity::current(&self.endpoint, window, cx);
        let mut notify = self.notify.notify.clone();
        notify.hold = self.notify.hold_updates();
        let messages = self.notifications.observe_at(
            snapshot.state.workspaces(),
            &notify,
            self.review_enabled,
            &activity,
            now,
        );
        notifications::deliver(notifications::qualify(
            snapshot.state.repo_name(),
            &snapshot.state.repo,
            messages,
        ));
        self.notification_timer = self.notifications.deadline(&activity).map(|deadline| {
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let _ = view.update(cx, |view, cx| view.notify_snapshot(None, cx));
            })
        });
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened {
            self.close(cx);
        } else {
            self.opened = true;
            self.focus.focus(window, cx);
        }
        cx.notify();
    }
    fn close(&mut self, cx: &mut Context<Self>) {
        self.opened = false;
        self.bulk_confirm = None;
        self.memory_open = false;
        self.settle_warning = None;
        cx.emit(OpenWorkspace(self.selected.clone()));
        cx.notify();
    }

    fn request_act(
        &mut self,
        id: &str,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let warning = self
            .snapshot
            .as_ref()
            .and_then(|s| s.state.workspace(id))
            .filter(|_| action == Action::Stop)
            .and_then(crate::workspaces::agent_close_warning);
        if let Some(message) = warning {
            let answer = window.prompt(
                PromptLevel::Warning,
                &message,
                None,
                &["Cancel", "Stop agent"],
                cx,
            );
            let id = id.to_owned();
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(1) {
                    let _ = view.update(cx, |view, cx| view.act(&id, action, cx));
                }
            })
            .detach();
        } else {
            self.act(id, action, cx);
        }
    }

    /// One ⚠ after the Sessions title for the poll and command errors.
    fn sessions_error(&self) -> Option<crate::ui::kit::ErrorMark> {
        let text = [self.error.as_deref(), self.command_error.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then(|| crate::ui::kit::ErrorMark::new("sessions-error", text))
    }

    fn settle(&mut self, id: String, force: bool, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.command_error = None;
        self.settle_warning = None;
        let updates = daemon::mutate(
            self.endpoint.clone(),
            daemon::Mutation::Settle {
                task: id,
                settled: true,
                force,
            },
        );
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(daemon::MutationResult::Uncommitted { task, count }) => {
                            view.settle_warning = Some((task, count))
                        }
                        Ok(_) => {}
                        Err(error) => view.command_error = Some(error),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn act(&mut self, id: &str, action: Action, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let Some(task) = snapshot
            .state
            .workspaces()
            .find(|t| t.id == id || t.shells.iter().any(|s| s.id == id))
        else {
            return;
        };
        let shell = id != task.id;
        if !actions(task, shell).contains(&action) {
            return;
        }
        if action == Action::Open {
            self.selected = id.to_string();
            self.close(cx);
            return;
        }
        if action == Action::Settle {
            self.settle(id.to_owned(), false, cx);
            return;
        }
        self.execute(vec![(id.to_string(), action)], false, cx);
    }

    fn execute(
        &mut self,
        commands: Vec<(String, Action)>,
        finished_only: bool,
        cx: &mut Context<Self>,
    ) {
        if self.pending || commands.is_empty() {
            return;
        }
        self.pending = true;
        self.command_error = None;
        let endpoint = self.endpoint.clone();
        let updates = settings::background(move || {
            let mut errors = Vec::new();
            for (id, action) in commands {
                // Recheck bulk eligibility against fresh state before each mutation.
                let result = perform(&endpoint, &id, action, finished_only);
                if let Err(error) = result {
                    errors.push(format!("{id}: {error}"));
                }
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors.join("\n"))
            }
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.pending = false;
                    view.command_error = result.err();
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn bulk_selected(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let commands = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.state
                    .tasks
                    .iter()
                    .filter(|task| ids.contains(&task.id) && finished_idle(task))
                    .map(|task| (task.id.clone(), Action::Hibernate))
                    .collect()
            })
            .unwrap_or_default();
        self.execute(commands, true, cx);
    }

    fn menu(owner: WeakEntity<Self>, id: &str, cx: &App) -> Vec<MenuEntry> {
        let Some(view) = owner.upgrade() else {
            return vec![];
        };
        let view = view.read(cx);
        let Some(task) = view.snapshot.as_ref().and_then(|s| {
            s.state
                .workspaces()
                .find(|t| t.id == id || t.shells.iter().any(|s| s.id == id))
        }) else {
            return vec![];
        };
        let available = actions(task, task.id != id);
        let displayed = if task.id != id {
            available.clone()
        } else {
            let mut displayed = vec![
                Action::Open,
                if task.status == "hibernated" {
                    Action::Wake
                } else {
                    Action::Hibernate
                },
            ];
            if available.contains(&Action::Interrupt) {
                displayed.push(Action::Interrupt);
            }
            displayed.extend([Action::Stop, Action::Settle]);
            displayed
        };
        displayed
            .into_iter()
            .map(|action| {
                let owner = owner.clone();
                let id = id.to_string();
                crate::command_menu::item(
                    action.key(),
                    if task.id != id && action == Action::Stop {
                        "Close shell"
                    } else {
                        action.label()
                    },
                )
                .disabled(view.pending || !available.contains(&action))
                .on_select(move |window, cx| {
                    let _ = owner.update(cx, |view, cx| view.request_act(&id, action, window, cx));
                })
                .into()
            })
            .collect()
    }

    fn row(
        &self,
        task: &TaskInfo,
        shell: Option<&ShellInfo>,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = shell.map_or(&task.id, |shell| &shell.id);
        let process = shell.map_or(task.process, |shell| shell.process);
        let shared = shell.is_none() && task.shared_daemon;
        let members = self
            .snapshot
            .as_ref()
            .map(|snapshot| crate::workspaces::agents(&snapshot.state, &task.id))
            .unwrap_or_default();
        let projected = crate::workspaces::workspace_presentation(task, &members);
        let task = &projected;
        let presentation = crate::workspaces::attention_presentation(task, &task.workspace_status);
        let color = if shell.is_none() {
            presentation.color()
        } else {
            ACCENT
        };
        let owner = cx.weak_entity();
        let menu_id = id.clone();
        let open_id = id.clone();
        let buttons = div().flex().gap(px(SPACE_1)).items_center().child(
            Button::new(SharedString::from(format!("open-{id}")))
                .ghost()
                .opacity(0.)
                .group_hover("session-row", |style| style.opacity(1.))
                .focus(|style| style.opacity(1.))
                .label("Open")
                .h(px(CONTROL))
                .px(px(SPACE_2))
                .text_size(px(DETAIL_TEXT))
                .tooltip("Open workspace")
                .disabled(self.pending || self.error.is_some())
                .on_click(cx.listener(move |view, _, _, cx| view.act(&open_id, Action::Open, cx))),
        );
        let buttons = if let Some((_, menu)) = self.menus.get(id) {
            buttons.child(
                DropdownMenu::new(SharedString::from(format!("actions-{id}")), menu)
                    .trigger(
                        Button::new(SharedString::from(format!("more-{id}")))
                            .ghost()
                            .opacity(0.)
                            .group_hover("session-row", |style| style.opacity(1.))
                            .focus(|style| style.opacity(1.))
                            .icon(Icon::from(IconName::Ellipsis).size(px(ICON)))
                            .w(px(CONTROL))
                            .p_0()
                            .tooltip("Session actions")
                            .accessibility_label("Session actions")
                            .h(px(CONTROL)),
                    )
                    .items(move |_, cx| Self::menu(owner.clone(), &menu_id, cx)),
            )
        } else {
            buttons
        };
        let title = shell.map_or_else(
            || {
                self.snapshot
                    .as_ref()
                    .map(|snapshot| crate::workspaces::session_title(&snapshot.state, task))
                    .unwrap_or_else(|| crate::workspaces::workspace_name(task).to_owned())
            },
            |s| s.title.clone(),
        );
        let title = crate::short_text::clip(&title, crate::short_text::Limit::Row);
        let row = div()
            .id(SharedString::from(format!("session-{id}")))
            .group("session-row")
            .w_full()
            .min_w_0()
            .h(px(ROW))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(GUIDE))
            .hover(|style| style.bg(rgb(HOVER)))
            .child(cell(
                self.snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.state.repo_name())
                    .unwrap_or("Project")
                    .to_owned(),
                4.,
            ))
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(7.)
                    .min_w_0()
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .children(
                        shell
                            .is_none()
                            .then(|| crate::workspaces::workspace_mark(task, PANEL)),
                    )
                    .child(indented_cell(
                        title,
                        1.,
                        if shell.is_some() { INDENT } else { 0. },
                    )),
            )
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(5.)
                    .min_w_0()
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .text_size(px(SMALL_TEXT))
                    .child(crate::workspaces::agent_icon(if shell.is_some() {
                        Some("shell")
                    } else {
                        task.agent.as_deref()
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if shell.is_some() {
                                "Shell".to_string()
                            } else {
                                crate::workspaces::numbered_agent_label(task, &members)
                            }),
                    ),
            )
            .child(
                div()
                    .flex_basis(px(0.))
                    .flex_grow(4.)
                    .min_w_0()
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(color))
                    .children(
                        shell
                            .is_none()
                            .then(|| crate::workspaces::workspace_trailing_mark(task))
                            .flatten(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(if shell.is_none() {
                                presentation.short_name().to_owned()
                            } else {
                                "running".to_owned()
                            }),
                    )
                    .children(
                        shell
                            .is_none()
                            .then(|| crate::workspaces::need_age(task.need_since, now))
                            .flatten(),
                    ),
            )
            .child(cell(
                if shell.is_some() {
                    "—".into()
                } else {
                    relative(task.last_progress_at, now)
                },
                4.,
            ))
            .child(cell(memory(process, shared), 3.))
            .child(cell(
                process
                    .map(|p| format!("{:.1}%", p.cpu))
                    .unwrap_or_else(|| "—".into()),
                3.,
            ))
            .child(cell(
                if shell.is_some() || task.approval.is_empty() {
                    "—"
                } else {
                    &task.approval
                },
                3.,
            ))
            .child(div().w(px(ACTION_WIDTH)).flex_none().child(buttons));
        let row = if let Some((menu, _)) = self.menus.get(id) {
            let owner = cx.weak_entity();
            let id = id.clone();
            ContextMenu::new(SharedString::from(format!("session-context-{id}")), menu)
                .items(move |_, cx| Self::menu(owner.clone(), &id, cx))
                .child(row)
                .into_any_element()
        } else {
            row.into_any_element()
        };
        let Some((_, count)) = self
            .settle_warning
            .as_ref()
            .filter(|(target, _)| target == id)
        else {
            return row;
        };
        let message = crate::workspaces::settle_warning(&task.title, *count);
        let owner = cx.weak_entity();
        let dismiss = owner.clone();
        let confirm = owner.clone();
        let id = id.clone();
        gpui_kit::base::Popover::new(SharedString::from(format!("monitor-settle-{id}")))
            .anchor(Anchor::TopRight)
            .open(true)
            .offset(px(SPACE_1))
            .trigger_with(move |_, _, _| row)
            .on_open_change(move |open, _, cx| {
                if !open {
                    let _ = dismiss.update(cx, |view, cx| {
                        view.settle_warning = None;
                        cx.notify();
                    });
                }
            })
            .content(move |_, _, _| {
                div()
                    .w(px(280.))
                    .p(px(SPACE_3))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(ROW_RADIUS))
                    .text_color(rgb(TEXT))
                    .text_size(px(SMALL_TEXT))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_3))
                    .child(message)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(SPACE_2))
                            .child(
                                Button::new("monitor-cancel-settle")
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(move |_, _, cx| {
                                        let _ = owner.update(cx, |view, cx| {
                                            view.settle_warning = None;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .child(
                                Button::new("monitor-force-settle")
                                    .label("Settle anyway")
                                    .on_click(move |_, _, cx| {
                                        let _ = confirm.update(cx, |view, cx| {
                                            view.settle(id.clone(), true, cx)
                                        });
                                    }),
                            ),
                    )
            })
            .into_any_element()
    }

    fn sessions(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let totals = self.snapshot.as_ref().map(|s| &s.totals);
        let memory = usage::popover(
            totals.and_then(|t| t.usage),
            self.memory_open,
            &self.memory_focus,
            {
                let owner = cx.weak_entity();
                move |open, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.memory_open = open;
                        cx.notify();
                    });
                }
            },
        );
        let summary = totals
            .map(|t| {
                format!(
                    " · {} · {} hibernated · {} waiting · {} stuck",
                    self.snapshot
                        .as_ref()
                        .map(|s| s.state.running_agent_label())
                        .unwrap_or_default(),
                    t.hibernated,
                    t.waiting,
                    t.stuck
                )
            })
            .unwrap_or_else(|| "Loading sessions…".into());
        let targets = self
            .snapshot
            .as_ref()
            .map(|s| finished_targets(&s.state))
            .unwrap_or_default();
        let bulk_disabled = self.pending || self.error.is_some() || targets.is_empty();
        let names = self
            .bulk_confirm
            .as_ref()
            .map(|targets| targets.iter().map(|(_, name)| name.clone()).collect())
            .unwrap_or_default();
        let owner = cx.weak_entity();
        let confirm = owner.clone();
        let bulk = div()
            .id("hibernate-finished-tip")
            .flex_none()
            .managed_tooltip(
                if targets.is_empty() {
                    "No idle agents"
                } else {
                    "Hibernate idle agents"
                },
                window,
                cx,
            )
            .child(hibernate_confirmation(
                Button::new("hibernate-finished")
                    .outline()
                    .label(format!("Hibernate finished ({})", targets.len()))
                    .h(px(ROW))
                    .px(px(SPACE_2))
                    .flex_none()
                    .disabled(bulk_disabled)
                    .when(bulk_disabled, |button| {
                        button
                            .bg(rgb(TAB_BAR))
                            .text_color(rgb(MUTED))
                            .border_color(rgb(BORDER))
                    }),
                names,
                self.bulk_confirm.is_some(),
                move |open, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.bulk_confirm = open.then(|| {
                            view.snapshot
                                .as_ref()
                                .map(|snapshot| {
                                    finished_targets(&snapshot.state)
                                        .iter()
                                        .map(|task| {
                                            (
                                                task.id.clone(),
                                                crate::workspaces::workspace_name(task).to_owned(),
                                            )
                                        })
                                        .collect()
                                })
                                .unwrap_or_default()
                        });
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = confirm.update(cx, |view, cx| {
                        if let Some(targets) = view.bulk_confirm.take() {
                            view.bulk_selected(
                                &targets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
                                cx,
                            );
                        }
                        cx.notify();
                    });
                },
            ));
        let settle = (self.filter == Filter::Merged).then(|| {
            let count = self.snapshot.as_ref().map_or(0, |snapshot| {
                crate::workspaces::settle_merged::Plan::new(&snapshot.state).len()
            });
            let disabled = self.pending || self.error.is_some() || count == 0;
            Button::new("settle-merged")
                .outline()
                .label(format!("Settle merged ({count})…"))
                .h(px(ROW))
                .px(px(SPACE_2))
                .flex_none()
                .disabled(disabled)
                .when(disabled, |button| {
                    button
                        .bg(rgb(TAB_BAR))
                        .text_color(rgb(MUTED))
                        .border_color(rgb(BORDER))
                })
                .on_click(cx.listener(|view, _, window, cx| {
                    crate::workspaces::settle_merged::request(view, window, cx)
                }))
        });
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut table = div().w_full().min_w_0().flex().flex_col().child(
            div()
                .h(px(ROW))
                .flex_none()
                .flex()
                .items_center()
                .bg(rgb(TAB_BAR))
                .text_color(rgb(MUTED))
                .children(
                    [
                        ("Project", 4.),
                        ("Workspace", 7.),
                        ("Agent / profile", 5.),
                        ("Status", 4.),
                        ("Last progress", 4.),
                        ("RSS", 3.),
                        ("CPU", 3.),
                        ("Approval", 3.),
                    ]
                    .map(|(label, width)| cell(label, width)),
                )
                .child(
                    div()
                        .w(px(ACTION_WIDTH))
                        .flex_none()
                        .px(px(SPACE_2))
                        .child("Actions"),
                ),
        );
        if let Some(snapshot) = &self.snapshot {
            let tasks = sorted_tasks(&snapshot.state, self.filter);
            if tasks.is_empty() {
                table = table.child(
                    div()
                        .p(px(SPACE_3))
                        .text_color(rgb(MUTED))
                        .child("No sessions match this filter."),
                );
            }
            for task in tasks {
                if has_agent_session(task) {
                    table = table.child(self.row(task, None, now, cx));
                }
                for shell in &task.shells {
                    table = table.child(self.row(task, Some(shell), now, cx));
                }
            }
        }
        div().size_full().flex().flex_col().bg(rgb(PANEL)).overflow_hidden()
            .child(div().px(px(SPACE_3)).py(px(SPACE_2)).flex().flex_col().gap(px(SPACE_1))
                .child(div().flex().items_center().gap(px(SPACE_1)).child("Sessions").children(self.sessions_error()))
                .child(div().flex().flex_wrap().items_center().text_size(px(SMALL_TEXT)).text_color(rgb(MUTED)).child(memory).child(summary)))
            .child(div().flex().items_start().gap(px(SPACE_2)).px(px(SPACE_2)).pb(px(SPACE_2))
                .child(div().flex_1().min_w_0().flex().flex_wrap().gap(px(SPACE_1))
                    .children([(Filter::All,"All"), (Filter::NeedsYou,"Needs you"), (Filter::Stuck,"Stuck"), (Filter::Finished,"Finished"), (Filter::Hibernated,"Hibernated"), (Filter::Merged,"Merged")]
                        .map(|(filter,label)| Button::new(label).ghost().label(label).selected(self.filter == filter).h(px(ROW)).px(px(SPACE_2))
                            .on_click(cx.listener(move |view, _, _, cx| { view.filter = filter; cx.notify(); })))))
                .child(bulk)
                .children(settle))
            .child(div().id("sessions-vertical-scroll").w_full().min_w_0().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll)
                .child(div().w_full().min_w_0().child(table)))
            .child(div().text_size(px(DETAIL_TEXT)).text_color(rgb(MUTED)).px(px(SPACE_3)).py(px(SPACE_1))
                .child("~ Codex uses a shared app-server outside its process tree; RSS under-reports its real use. Esc closes this view."))
    }
}

impl crate::workspaces::settle_merged::Host for Panels {
    fn settle_endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    fn settle_state(&self) -> Option<&State> {
        self.snapshot.as_ref().map(|snapshot| &snapshot.state)
    }

    fn settled(&mut self, task: TaskInfo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(existing) = self.snapshot.as_mut().and_then(|snapshot| {
            snapshot
                .state
                .tasks
                .iter_mut()
                .find(|existing| existing.id == task.id)
        }) {
            *existing = task;
        }
        cx.notify();
    }

    fn settle_report(&mut self, failures: Option<String>, running: bool, cx: &mut Context<Self>) {
        self.command_error = failures;
        self.pending = running;
        cx.notify();
    }
}

impl Render for Panels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let overlay = self.opened.then(|| {
            let bounds = page_bounds(
                viewport,
                if self.projects_open {
                    self.projects_width
                } else {
                    0.
                },
            );
            div()
                .absolute()
                .left(bounds.origin.x - viewport.width + px(CONTROL_WIDTH))
                .bottom(px(STATUS_HEIGHT))
                .w(bounds.size.width)
                .h(bounds.size.height)
                .min_w_0()
                .overflow_hidden()
                .track_focus(&self.focus)
                .occlude()
                .bg(rgb(PANEL))
                .text_color(rgb(TEXT))
                .text_size(px(UI_TEXT))
                .capture_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" && !view.memory_open {
                        view.close(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(self.sessions(window, cx))
        });
        div()
            .relative()
            .w(px(CONTROL_WIDTH))
            .h(px(STATUS_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .bg(rgb(CHROME))
            .child(
                Button::new("sessions-view")
                    .ghost()
                    .icon(Icon::new(IconName::Activity.path()).size(px(ICON)))
                    .label("Sessions")
                    .selected(self.opened)
                    .w(px(ROW * 4.))
                    .h(px(CONTROL))
                    .px(px(SPACE_1))
                    .text_size(px(SMALL_TEXT))
                    .on_click(cx.listener(|view, _, window, cx| view.toggle(window, cx))),
            )
            .children(overlay.map(|overlay| deferred(overlay).with_priority(100)))
    }
}

/// Keyed view state keeps unsaved edits and subscriptions alive while terminals render.
pub fn status_bar<T: 'static>(
    base: AnyElement,
    panels: Entity<Panels>,
    projects: bool,
    projects_width: f32,
    selected: String,
    cx: &mut Context<T>,
) -> Div {
    panels.update(cx, |view, cx| {
        notifications::activity::selected(view.notification_window, &view.endpoint, &selected, cx);
        view.projects_open = projects;
        view.projects_width = projects_width;
        view.selected = selected;
    });
    div()
        .h(px(STATUS_HEIGHT))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .child(div().flex_1().min_w_0().child(base))
        .child(panels)
}

fn cell(text: impl Into<SharedString>, units: f32) -> Div {
    indented_cell(text, units, 0.)
}

fn indented_cell(text: impl Into<SharedString>, units: f32, indent: f32) -> Div {
    div()
        .flex_basis(px(0.))
        .flex_grow(units)
        .min_w_0()
        .px(px(SPACE_2))
        .text_size(px(SMALL_TEXT))
        .child(
            div()
                .min_w_0()
                .pl(px(indent))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(text.into()),
        )
}

fn memory(process: Option<Process>, shared: bool) -> String {
    process
        .map(|p| format!("{}{:.0} MB", if shared { "~" } else { "" }, p.rss_mb))
        .unwrap_or_else(|| "—".into())
}
#[derive(Deserialize)]
struct PollConfig {
    #[serde(flatten)]
    settings: Config,
    #[serde(default)]
    review: ReviewGate,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct ReviewGate {
    enabled: bool,
}

type PollUpdate = (daemon::PollUpdate<Snapshot>, Option<PollConfig>);
#[derive(Deserialize)]
struct UsageSample {
    #[serde(flatten)]
    usage: daemon::ResourceUsage,
    #[serde(default)]
    rss_mb: f64,
    #[serde(default)]
    processes: HashMap<String, Process>,
}

fn poll(endpoint: Endpoint) -> gpui_kit::base::async_util::Receiver<PollUpdate> {
    let (sender, receiver) = gpui_kit::base::async_util::unbounded();
    std::thread::spawn(move || {
        let mut next_config = Instant::now();
        let mut health = daemon::PollHealth::default();
        let mut etag: Option<String> = None;
        let mut last: Option<Snapshot> = None;
        let mut usage: Option<UsageSample> = None;
        let mut next_usage = Instant::now();
        while !sender.is_closed() {
            let start = Instant::now();
            let config = if start >= next_config {
                next_config = start + Duration::from_secs(10);
                daemon::request_json(&endpoint, "GET", "/api/config/scopes", None).ok()
            } else {
                None
            };
            let usage_changed = start >= next_usage;
            if usage_changed {
                next_usage = start + Duration::from_secs(10);
                usage = daemon::request_json(&endpoint, "GET", "/api/usage", None).ok();
            }
            let request_tag = etag.clone();
            let endpoint = endpoint.clone();
            let snapshot = daemon::poll_request(
                &mut health,
                move || {
                    daemon::fetch_json_conditional::<Snapshot>(
                        &endpoint,
                        "/api/state",
                        request_tag.as_deref(),
                    )
                },
                || {
                    sender
                        .try_send((
                            daemon::PollUpdate {
                                result: Err("Reconnecting…".into()),
                                reconnecting: true,
                            },
                            None,
                        ))
                        .is_ok()
                },
            );
            let result = match snapshot.result {
                Ok((updated, tag)) => {
                    etag = tag;
                    let changed = updated.is_some() || usage_changed;
                    if let Some(updated) = updated {
                        last = Some(updated);
                    }
                    if changed && let Some(last) = &mut last {
                        last.totals.usage = usage.as_ref().map(|sample| sample.usage);
                        last.totals.rss_mb = usage.as_ref().map_or(0., |sample| sample.rss_mb);
                        for task in
                            std::iter::once(&mut last.state.root).chain(&mut last.state.tasks)
                        {
                            task.process = usage
                                .as_ref()
                                .and_then(|sample| sample.processes.get(&task.id).copied());
                            for shell in &mut task.shells {
                                shell.process = usage
                                    .as_ref()
                                    .and_then(|sample| sample.processes.get(&shell.id).copied());
                            }
                        }
                    }
                    if changed {
                        last.clone().ok_or_else(String::new)
                    } else {
                        Err(String::new())
                    }
                }
                Err(error) => {
                    etag = None;
                    Err(error)
                }
            };
            let snapshot = daemon::PollUpdate {
                result,
                reconnecting: snapshot.reconnecting,
            };
            if sender.try_send((snapshot, config)).is_err() {
                break;
            }
            std::thread::sleep(
                health
                    .next_poll(start, Duration::from_secs(1))
                    .saturating_duration_since(Instant::now()),
            );
        }
    });
    receiver
}

fn perform(
    endpoint: &Endpoint,
    id: &str,
    action: Action,
    finished_only: bool,
) -> Result<(), String> {
    let snapshot: Snapshot = daemon::request_json(endpoint, "GET", "/api/state", None)?;
    let task = snapshot
        .state
        .workspaces()
        .find(|t| t.id == id || t.shells.iter().any(|s| s.id == id))
        .ok_or("Session no longer exists")?;
    let shell = task.id != id;
    if finished_only && !finished_idle(task) {
        return Ok(());
    }
    if !actions(task, shell).contains(&action) {
        return Err("Session changed; action is no longer available".into());
    }
    let segment = daemon::path_segment(id);
    let (method, path, body) = if shell {
        ("DELETE", format!("/api/shells/{segment}"), None)
    } else {
        let (command, body) = match action {
            Action::Hibernate => ("hibernate", serde_json::json!({})),
            Action::Wake => ("wake", serde_json::json!({})),
            Action::Interrupt => ("input", serde_json::json!({"text":"\u{1b}","enter":false})),
            Action::Stop => ("kill", serde_json::json!({})),
            Action::Settle => ("settle", serde_json::json!({"settled":true})),
            Action::Open => return Ok(()),
        };
        (
            "POST",
            format!("/api/tasks/{segment}/{command}"),
            Some(body),
        )
    };
    daemon::request_json::<serde_json::Value>(endpoint, method, &path, body).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Filter, Process, Snapshot, TaskInfo, actions, finished_idle, memory, perform,
        relative, sorted_tasks, status_rank,
    };
    use crate::daemon::Endpoint;
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Read, Write};

    #[gpui_kit::test]
    fn context_menu_session_and_shell_rows_have_one_panel(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{
            AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Role,
            Styled as _, Window,
            base::Root,
            div, px, size,
            test::{TestQueryExt as _, TestWindowExt as _},
        };
        struct Host(Entity<super::Panels>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let task = view.snapshot.as_ref().unwrap().state.tasks[0].clone();
                    div()
                        .w_full()
                        .child(view.row(&task, None, 0, cx))
                        .child(view.row(&task, Some(&task.shells[0]), 0, cx))
                })
            }
        }
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.open_window(size(px(1200.), px(400.)), |window, cx| {
            let panels = cx.new(|cx| {
                let mut view =
                    super::Panels::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), window, cx);
                let mut task = wire_task("working", "working");
                task["shells"] =
                    json!([{"id":"t1.1", "task":"t1", "title":"Shell 1", "cwd":"/fixture"}]);
                view.snapshot = Some(serde_json::from_value(snapshot(vec![task])).unwrap());
                for id in ["t1", "t1.1"] {
                    let menu = cx.new(gpui_cn::MenuState::new);
                    let dropdown = cx.new(gpui_cn::MenuState::new);
                    cx.observe(&menu, |_, _, cx| cx.notify()).detach();
                    view.menus.insert(id.into(), (menu, dropdown));
                }
                view
            });
            let host = cx.new(|cx| {
                cx.observe(&panels, |_, _, cx| cx.notify()).detach();
                Host(panels)
            });
            Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for target in ["session-context-t1", "session-context-t1.1"] {
                window.right_click(target, cx);
                window.render_frame(cx);
                assert_eq!(window.find_all_by_role(Role::Menu).len(), 1, "{target}");
                assert_eq!(
                    window.find_all_by_role(Role::MenuItem)[0].label(),
                    Some("Open")
                );
                window.press("escape", cx);
                window.render_frame(cx);
                assert!(window.find_all_by_role(Role::Menu).is_empty());
            }
        })
        .unwrap();
    }

    #[test]
    fn config_poll_reads_the_review_gate_without_changing_notification_settings() {
        let missing: super::PollConfig = serde_json::from_value(json!({})).unwrap();
        assert!(!missing.review.enabled);
        let current: super::PollConfig = serde_json::from_value(json!({
            "review": {"enabled":true, "profile":"reviewer"},
            "notify": {"done":true, "waiting":false, "stuck":true}
        }))
        .unwrap();
        assert!(current.review.enabled);
        assert!(current.settings.notify.done);
        assert!(!current.settings.notify.waiting);
        let layered: super::PollConfig = serde_json::from_value(json!({
            "notify":{"done":true},
            "_layers":{
                "global":{},"project":{"notify":{"hold":false}},"global_effective":{},
                "global_path":"/fixture/global.json","project_path":"/fixture/project.json","errors":[]
            }
        })).unwrap();
        assert!(!layered.settings.hold_updates());
    }

    #[gpui_kit::test]
    fn monitor_confirms_busy_stop_and_shows_settle_anyway(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{
            AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Window,
            base::Root, div, px, size, test::TestWindowExt as _,
        };
        struct Host(Entity<super::Panels>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let task = view.snapshot.as_ref().unwrap().state.tasks[0].clone();
                    view.row(&task, None, 0, cx)
                })
            }
        }
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut panels = None;
        let window = cx.open_window(size(px(1000.), px(400.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view =
                    super::Panels::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), window, cx);
                view.snapshot = Some(
                    serde_json::from_value(snapshot(vec![wire_task("done", "working")])).unwrap(),
                );
                view
            });
            panels = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Host(view)
            });
            Root::new(host, window, cx)
        });
        let panels = panels.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            panels.update(cx, |view, cx| {
                view.request_act("t1", Action::Stop, window, cx)
            });
        })
        .unwrap();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            panels.update(cx, |view, cx| {
                assert!(!view.pending);
                view.settle_warning = Some(("t1".into(), 3));
                cx.notify();
            });
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("monitor-force-settle").label(),
                Some("Settle anyway")
            );
            window.click("monitor-cancel-settle", cx);
            assert!(panels.read(cx).settle_warning.is_none());
        })
        .unwrap();
    }

    #[test]
    fn shell_indent_does_not_change_the_column_box_or_flex_allocation() {
        use gpui_kit::Styled;
        let mut header = super::cell("Workspace", 7.);
        let mut agent = super::cell("t14 · Agent", 7.);
        let mut shell = super::indented_cell("Shell 1", 7., crate::theme::INDENT);
        assert_eq!(header.style().padding, shell.style().padding);
        assert_eq!(agent.style().padding, shell.style().padding);
        assert_eq!(header.style().flex_basis, shell.style().flex_basis);
        assert_eq!(header.style().flex_grow, shell.style().flex_grow);
    }

    #[test]
    fn sessions_covers_the_right_dock_at_minimum_and_default_window_sizes() {
        use gpui_kit::{px, size};
        for width in [1000., 1440.] {
            let viewport = size(px(width), px(920.));
            for projects in [true, false] {
                let sessions = super::page_bounds(viewport, if projects { 190. } else { 0. });
                assert_eq!(sessions.right(), viewport.width);
                assert_eq!(
                    sessions.bottom(),
                    viewport.height - px(crate::theme::STATUS_HEIGHT)
                );
            }
        }
    }

    #[test]
    fn shared_running_agent_definition_excludes_shells_and_nonlive_terminals() {
        let mut shell = wire_task("idle", "idle");
        shell["id"] = json!("shell");
        shell["agent"] = json!("shell");
        let mut frozen = wire_task("hibernated", "exited");
        frozen["id"] = json!("frozen");
        let mut exited = wire_task("done", "exited");
        exited["id"] = json!("exited");
        exited["exit_code"] = json!(0);
        let snapshot: Snapshot = serde_json::from_value(snapshot(vec![
            wire_task("waiting", "waiting"),
            shell,
            frozen,
            exited,
        ]))
        .unwrap();
        assert_eq!(snapshot.state.running_agent_label(), "1 running agent");
        let targets = super::finished_targets(&snapshot.state);
        assert!(targets.is_empty());
    }

    fn snapshot(tasks: Vec<Value>) -> Value {
        json!({"repo":"/repo", "name":"Test", "progress":{"done":0,"total":0}, "modules":[],
            "root":{"id":"root","title":"Root","role":null,"agent":null,"status":"draft","has_terminal":false}, "tasks":tasks})
    }

    #[test]
    fn sessions_poll_retains_state_on_304_and_reads_usage_separately() {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            respond(&listener, "GET", "/api/config/scopes", None, json!({}));
            respond(
                &listener,
                "GET",
                "/api/usage",
                None,
                json!({
                    "server_rss_mb":12., "total_rss_mb":12.,
                    "pty_hosts":{"count":0,"rss_mb":0.},
                    "leftover_hosts":{"count":0,"rss_mb":0.},
                    "agents_rss_mb":0., "shells_rss_mb":0., "checks_rss_mb":0.,
                    "approximate":false, "rss_mb":0., "processes":{}
                }),
            );
            for index in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    request.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                assert!(request.starts_with("GET /api/state HTTP/1.0\r\n"));
                assert_eq!(request.contains("If-None-Match: \"sessions\""), index > 0);
                let body = if index == 0 {
                    snapshot(vec![wire_task("idle", "idle")]).to_string()
                } else {
                    String::new()
                };
                let status = if index == 0 {
                    "200 OK"
                } else {
                    "304 Not Modified"
                };
                write!(
                    socket,
                    "HTTP/1.0 {status}\r\nETag: \"sessions\"\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let updates = super::poll(endpoint);
        let mut saved = None;
        let mut error = None;
        for _ in 0..2 {
            let deadline = std::time::Instant::now() + crate::test_wait::LIMIT;
            loop {
                if let Ok((update, _)) = updates.try_recv() {
                    update.apply(&mut saved, &mut error);
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let saved = saved.unwrap();
        assert_eq!(saved.state.tasks[0].id, "t1");
        assert_eq!(saved.totals.usage.unwrap().server_rss_mb, 12.);
        assert!(error.is_none());
        drop(updates);
        server.join().unwrap();
    }

    fn wire_task(status: &str, activity: &str) -> Value {
        json!({"id":"t1","title":"Build","role":null,"agent":"claude", "status":status,
            "activity_status":activity,"has_terminal":true,"session":{"id":"saved"},
            "workspace_status":crate::workspace_status::WorkspaceStatus::new(if matches!(activity, "waiting" | "stuck") { activity } else { status })})
    }

    fn respond(
        listener: &crate::daemon::socket_test_support::Listener,
        method: &str,
        path: &str,
        body: Option<Value>,
        response: Value,
    ) {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(crate::test_wait::LIMIT))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, format!("{method} {path} HTTP/1.0\r\n"));
        let mut length = 0;
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse::<usize>().unwrap();
            }
        }
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(
            body,
            if bytes.is_empty() {
                None
            } else {
                Some(serde_json::from_slice(&bytes).unwrap())
            }
        );
        let body = response.to_string();
        write!(
            socket,
            "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }

    #[test]
    fn new_snapshot_fields_and_missing_defaults_are_parsed() {
        let missing: Snapshot =
            serde_json::from_value(snapshot(vec![wire_task("idle", "idle")])).unwrap();
        assert_eq!(missing.totals.rss_mb, 0.);
        assert!(missing.state.tasks[0].process.is_none());
        let mut value = snapshot(vec![wire_task("done", "idle")]);
        value["totals"] =
            json!({"agents_running":2,"rss_mb":42.5,"waiting":1,"stuck":2,"hibernated":3});
        value["tasks"][0]["process"] = json!({"pid":123,"rss_mb":12.5,"cpu":230.});
        value["tasks"][0]["shared_daemon"] = json!(true);
        value["tasks"][0]["shells"] = json!([{"id":"t1.1","task":"t1","title":"Shell 1","cwd":"/repo", "process":{"pid":124,"rss_mb":30.,"cpu":0.}}]);
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        assert_eq!(snapshot.totals.rss_mb, 42.5);
        assert_eq!(snapshot.state.tasks[0].process.unwrap().cpu, 230.);
        assert!(snapshot.state.tasks[0].shared_daemon);
        assert_eq!(snapshot.state.tasks[0].shells[0].process.unwrap().pid, 124);
    }

    #[test]
    fn sorting_prioritizes_attention_then_oldest_progress() {
        let mut newer = wire_task("working", "working");
        newer["id"] = json!("newer");
        newer["last_progress_at"] = json!(20);
        let mut older = newer.clone();
        older["id"] = json!("older");
        older["last_progress_at"] = json!(10);
        let mut waiting = wire_task("done", "waiting");
        waiting["id"] = json!("waiting");
        let snapshot: Snapshot =
            serde_json::from_value(snapshot(vec![newer, older, waiting])).unwrap();
        let ids: Vec<_> = sorted_tasks(&snapshot.state, Filter::All)
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["waiting", "older", "newer"]);
    }

    #[test]
    fn unstarted_agents_are_hidden_and_shell_only_workspaces_keep_their_shells() {
        let mut draft = wire_task("draft", "exited");
        draft["id"] = json!("draft");
        draft["has_terminal"] = json!(false);
        draft["session"] = Value::Null;
        draft["stage"] = json!({"after":"root", "queued":true});
        let mut exited = wire_task("exited", "exited");
        exited["id"] = json!("exited");
        exited["has_terminal"] = json!(false);
        exited["session"] = Value::Null;
        exited["dispatched_at"] = json!(1);
        let mut value = snapshot(vec![draft, exited]);
        value["root"]["shells"] =
            json!([{"id":"root.1", "task":"root", "title":"Shell", "cwd":"/repo"}]);
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        let tasks = sorted_tasks(&snapshot.state, Filter::All);
        assert_eq!(
            tasks
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["exited", "root"]
        );
        assert!(!super::has_agent_session(&snapshot.state.tasks[0]));
        assert!(!super::has_agent_session(&snapshot.state.root));
        assert_eq!(snapshot.state.root.shells.len(), 1);
    }

    #[test]
    fn monitor_lists_guest_agents_and_filters_their_needs() {
        let mut leader = wire_task("working", "working");
        leader["id"] = json!("leader");
        leader["workspace_status"] =
            json!(crate::workspace_status::WorkspaceStatus::new("waiting"));
        let mut tasks = vec![leader];
        for (id, status) in [
            ("merge", "waiting"),
            ("settle", "working"),
            ("spec", "idle"),
        ] {
            let mut child = wire_task(status, status);
            child["id"] = json!(id);
            child["label"] = json!(format!("{id} flow"));
            child["workspace"] = json!("leader");
            child["manual"] = json!(true);
            tasks.push(child);
        }
        let snapshot: Snapshot = serde_json::from_value(snapshot(tasks)).unwrap();
        for (filter, expected) in [
            (Filter::All, vec!["leader", "merge", "settle", "spec"]),
            (Filter::NeedsYou, vec!["leader", "merge"]),
        ] {
            let tasks = sorted_tasks(&snapshot.state, filter);
            assert_eq!(
                tasks
                    .iter()
                    .map(|task| task.id.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(tasks[0].workspace_status.key, "waiting");
            assert!(actions(tasks[0], false).contains(&Action::Stop));
        }
    }

    #[test]
    fn session_commands_use_contract_routes_and_escape_input_without_enter() {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            for (status, activity, command, body) in [
                (
                    "stuck",
                    "stuck",
                    "input",
                    json!({"text":"\u{1b}","enter":false}),
                ),
                ("done", "idle", "hibernate", json!({})),
                ("hibernated", "exited", "wake", json!({})),
                ("working", "working", "kill", json!({})),
                ("idle", "idle", "settle", json!({"settled":true})),
            ] {
                respond(
                    &listener,
                    "GET",
                    "/api/state",
                    None,
                    snapshot(vec![wire_task(status, activity)]),
                );
                respond(
                    &listener,
                    "POST",
                    &format!("/api/tasks/t1/{command}"),
                    Some(body),
                    json!({}),
                );
            }
            let mut task = wire_task("idle", "idle");
            task["shells"] = json!([{"id":"t1.1","task":"t1","title":"Shell 1","cwd":"/repo"}]);
            respond(&listener, "GET", "/api/state", None, snapshot(vec![task]));
            respond(&listener, "DELETE", "/api/shells/t1.1", None, json!({}));
            // A task that began waiting after the table rendered is skipped by bulk sleep.
            respond(
                &listener,
                "GET",
                "/api/state",
                None,
                snapshot(vec![wire_task("done", "waiting")]),
            );
        });
        for action in [
            Action::Interrupt,
            Action::Hibernate,
            Action::Wake,
            Action::Stop,
            Action::Settle,
        ] {
            perform(&endpoint, "t1", action, false).unwrap();
        }
        perform(&endpoint, "t1.1", Action::Stop, false).unwrap();
        perform(&endpoint, "t1", Action::Hibernate, true).unwrap();
        server.join().unwrap();
    }
    fn task() -> TaskInfo {
        TaskInfo {
            id: "t1".into(),
            status: "done".into(),
            activity_status: Some("idle".into()),
            has_terminal: true,
            session: Some(crate::daemon::AgentSession {
                agent: "claude".into(),
                id: "saved".into(),
            }),
            ..Default::default()
        }
    }
    #[test]
    fn bulk_sleep_excludes_waiting_working_compacting_unresumable_and_root() {
        assert!(finished_idle(&task()));
        for status in ["waiting", "working", "stuck", "starting", "exited"] {
            let mut task = task();
            task.activity_status = Some(status.into());
            assert!(!finished_idle(&task));
        }
        let mut t = task();
        t.id = "root".into();
        assert!(!finished_idle(&t));
        let mut t = task();
        t.compacting = true;
        assert!(!finished_idle(&t));
        let mut t = task();
        t.session = None;
        assert!(!finished_idle(&t));
        let mut t = task();
        t.settled = true;
        assert!(!finished_idle(&t));
        let mut t = task();
        t.workspace = Some("root".into());
        t.status = "idle".into();
        assert!(!actions(&t, false).contains(&Action::Settle));
    }

    #[test]
    fn lifecycle_actions_follow_the_shared_task_predicates() {
        for status in ["working", "waiting", "idle", "hibernated", "exited", "done"] {
            for resumable in [false, true] {
                for settled in [false, true] {
                    let mut task = task();
                    task.status = status.into();
                    task.activity_status = Some(status.into());
                    task.settled = settled;
                    if !resumable {
                        task.session = None;
                    }
                    let available = actions(&task, false);
                    assert_eq!(available.contains(&Action::Hibernate), task.can_hibernate());
                    assert_eq!(available.contains(&Action::Wake), task.can_wake());
                    assert_eq!(available.contains(&Action::Settle), task.can_settle());
                }
            }
        }
    }
    #[test]
    fn filters_use_canonical_status_even_when_raw_activity_disagrees() {
        let mut task = task();
        task.activity_status = Some("waiting".into());
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("done");
        assert!(!Filter::NeedsYou.matches(&task));
        assert!(Filter::Finished.matches(&task));
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("plan_pending");
        assert!(Filter::NeedsYou.matches(&task));
        assert!(!Filter::Finished.matches(&task));
        assert!(!Filter::Stuck.matches(&task));
        assert_eq!(status_rank(&task), 0);
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("stuck");
        assert!(Filter::Stuck.matches(&task));
        task.activity_status = Some("stuck".into());
        assert!(actions(&task, false).contains(&Action::Interrupt));
        task.status = "hibernated".into();
        task.activity_status = Some("exited".into());
        assert_eq!(
            actions(&task, false),
            vec![Action::Open, Action::Wake, Action::Settle]
        );
    }
    #[gpui_kit::test]
    fn merged_filter_uses_the_shared_helper_and_settles_only_eligible_rows(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{
            AppContext as _, Context, Entity, IntoElement, Render, Window,
            base::Root,
            px, size,
            test::{TestQueryExt as _, TestWindowExt as _},
        };
        struct Host(Entity<super::Panels>);
        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| view.sessions(window, cx))
            }
        }
        let merged = |id: &str, activity: &str| {
            let mut task = wire_task("done", activity);
            task["id"] = json!(id);
            task["title"] = json!(id);
            task["workspace_status"]["gate"] = json!("merged");
            task
        };
        let mut keyed = wire_task("done", "idle");
        keyed["id"] = json!("keyed");
        keyed["workspace_status"]["merge"]["key"] = json!("merged");
        let mut guest = merged("guest", "idle");
        guest["workspace"] = json!("live");
        let mut live = wire_task("working", "working");
        live["id"] = json!("live");
        let snapshot: Snapshot = serde_json::from_value(snapshot(vec![
            merged("quiet", "idle"),
            merged("busy", "working"),
            keyed,
            guest,
            live,
        ]))
        .unwrap();
        for task in snapshot.state.workspaces() {
            assert_eq!(
                Filter::Merged.matches(task),
                crate::workspaces::merged_workspace(task),
                "{}",
                task.id
            );
        }
        assert_eq!(
            sorted_tasks(&snapshot.state, Filter::Merged)
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["busy", "keyed", "quiet"]
        );
        let plan = crate::workspaces::settle_merged::Plan::new(&snapshot.state);
        assert_eq!(
            plan.targets
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["quiet", "keyed"]
        );
        assert_eq!(plan.skipped, ["busy"]);
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut panels = None;
        let window = cx.open_window(size(px(1400.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view =
                    super::Panels::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), window, cx);
                view.snapshot = Some(snapshot);
                view
            });
            panels = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Host(view)
            });
            Root::new(host, window, cx)
        });
        let panels = panels.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find_by_label("Settle merged (3)…").is_none());
            assert!(window.try_find_by_label("Merged").is_some());
            panels.update(cx, |view, cx| {
                view.filter = Filter::Merged;
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find_by_label("Settle merged (3)…").is_some());
        })
        .unwrap();
    }
    #[test]
    fn metadata_handles_unknown_future_and_shared_metrics() {
        assert_eq!(relative(None, 1000), "—");
        assert_eq!(relative(Some(2000), 1000), "just now");
        assert_eq!(relative(Some(0), 120000), "2m ago");
        assert_eq!(
            memory(
                Some(Process {
                    pid: 1,
                    rss_mb: 42.,
                    cpu: 0.
                }),
                true
            ),
            "~42 MB"
        );
    }
}
