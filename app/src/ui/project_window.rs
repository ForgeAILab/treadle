//! Window-wide project list. Per-repository async work stays in its Project entity.

use super::*;
use crate::project_store::{self, Saved, Selection};
use crate::workbench::{self, ProjectContext};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

const PANEL_WIDTH_SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

struct PendingPanelSave {
    generation: u64,
    saved: Saved,
}

enum PendingPoll {
    Done,
    Reschedule,
    Flush(Saved, u64),
}

static PENDING_PANEL_SAVES: OnceLock<Mutex<HashMap<PathBuf, PendingPanelSave>>> = OnceLock::new();
static SAVE_IO_LOCK: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
static NEXT_WRITE_GEN: AtomicU64 = AtomicU64::new(1);

fn next_write_gen() -> u64 {
    NEXT_WRITE_GEN.fetch_add(1, Ordering::Relaxed)
}

fn only_panel_widths_changed(previous: &Saved, next: &Saved) -> bool {
    previous.projects == next.projects
        && previous.selection == next.selection
        && previous.layouts == next.layouts
        && previous.panel_widths != next.panel_widths
}

fn pending_panel_saves() -> &'static Mutex<HashMap<PathBuf, PendingPanelSave>> {
    PENDING_PANEL_SAVES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn write_saved_ordered(path: &Path, saved: &Saved, write_gen: u64) {
    let lock = SAVE_IO_LOCK.get_or_init(|| Mutex::new(HashMap::new()));
    let mut last_written = lock.lock().unwrap_or_else(|e| e.into_inner());
    if last_written
        .get(path)
        .is_some_and(|&written| written >= write_gen)
    {
        return;
    }
    saved.save(path);
    last_written.insert(path.to_path_buf(), write_gen);
}

fn queue_pending_panel_save(path: &Path, saved: Saved) -> bool {
    let mut pending = pending_panel_saves()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = pending.get_mut(path) {
        entry.generation += 1;
        entry.saved = saved;
        false
    } else {
        pending.insert(
            path.to_path_buf(),
            PendingPanelSave {
                generation: 1,
                saved,
            },
        );
        true
    }
}

fn peek_pending_panel_gen(path: &Path) -> Option<u64> {
    let pending = pending_panel_saves()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    pending.get(path).map(|entry| entry.generation)
}

fn poll_pending_panel_save(path: &Path, expected_gen: u64) -> PendingPoll {
    let mut pending = pending_panel_saves()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = pending.get(path) else {
        return PendingPoll::Done;
    };
    if entry.generation != expected_gen {
        return PendingPoll::Reschedule;
    }
    let Some(entry) = pending.remove(path) else {
        return PendingPoll::Done;
    };
    PendingPoll::Flush(entry.saved, next_write_gen())
}

fn cancel_pending_panel_save(path: &Path) {
    let mut pending = pending_panel_saves()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    pending.remove(path);
}

fn flush_pending_panel_save(path: &Path) {
    let flushed = {
        let mut pending = pending_panel_saves()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        pending.remove(path).map(|entry| (entry.saved, next_write_gen()))
    };
    if let Some((saved, write_gen)) = flushed {
        write_saved_ordered(path, &saved, write_gen);
    }
}
mod initialization;
use initialization::InitDialog;
#[path = "home.rs"]
pub(super) mod home;
mod server_projects;
#[path = "switcher.rs"]
pub(super) mod switcher;

struct Entry {
    id: u64,
    path: Option<PathBuf>,
    persistent: bool,
    loading: bool,
    error: Option<String>,
    attach_retries: u8,
    view: Entity<Project>,
    watches: Vec<Subscription>,
    select_when_ready: bool,
}

fn is_transient_attach_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("timed out")
        || lower.contains("took more than")
        || lower.contains("isn't running")
        || lower.contains("retrying")
        || lower.contains("connection refused")
        || lower.contains("broken pipe")
        || lower.contains("connection reset")
}

pub struct Attach {
    attention_notice: Option<Instant>,
    permissions: Entity<crate::permissions::Setup>,
    fixture: Option<crate::fixture::Options>,
    init_dialog: Option<InitDialog>,
    init_generation: u64,
    quit_count: Option<usize>,
    quit_dont_ask: bool,
    quit_focus: FocusHandle,
    projects: Vec<Entry>,
    selected: Option<u64>,
    home: home::Home,
    next_id: u64,
    storage: Option<PathBuf>,
    saved: Saved,
    error: Option<String>,
    empty_projects_open: bool,
    sessions: Entity<crate::monitor::Sessions>,
    scroll: PanelScroll,
    tooltips: Rc<RefCell<IconTooltips>>,
    focus: FocusHandle,
    switcher: Option<switcher::Switcher>,
    server_list: server_projects::ServerList,
    _clicks: Option<Task<()>>,
    _server_projects: Option<Task<()>>,
}

impl Attach {
    pub fn fixture_selection(
        &mut self,
        options: crate::fixture::Options,
        projects: Vec<Endpoint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let report_task = options.select.clone();
        self.fixture = Some(options);
        for endpoint in projects {
            self.add_url(endpoint, window, cx);
            if let Some(entry) = self.projects.last_mut() {
                entry.select_when_ready = false;
            }
        }
        for entry in &mut self.projects {
            entry.persistent = true;
        }
        crate::fixture::open_report_when_ready(report_task, window, cx, |view, task, cx| {
            let project = view.active()?;
            let project = project.read(cx);
            project.state.as_ref()?.workspace(task)?;
            (project.selected == task).then(|| project.endpoint.clone())
        });
    }

    pub fn new(
        endpoint: Option<Endpoint>,
        clicks: Option<gpui_kit::base::async_util::Receiver<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let storage = project_store::location();
        let (saved, error) = match storage.as_deref().map(Saved::load).transpose() {
            Ok(saved) => (saved.unwrap_or_default(), None),
            Err(error) => (Saved::default(), Some(error)),
        };
        let sessions = cx.new(crate::monitor::Sessions::new);
        cx.subscribe_in(
            &sessions,
            window,
            |view, _, _: &crate::monitor::SessionsClosed, window, cx| {
                if let Some(project) = view.active() {
                    project.update(cx, |project, cx| project.focus_terminal(window, cx));
                } else {
                    view.focus_empty(window, cx);
                }
                cx.notify();
            },
        )
        .detach();
        let permissions = cx.new(|cx| crate::permissions::Setup::new(window, cx));
        let mut view = Self {
            attention_notice: None,
            permissions,
            fixture: None,
            init_dialog: None,
            init_generation: 0,
            quit_count: None,
            quit_dont_ask: false,
            quit_focus: cx.focus_handle(),
            projects: Vec::new(),
            selected: None,
            home: home::Home::load(
                storage
                    .as_deref()
                    .map(|p| p.with_file_name("home-seen.json"))
                    .as_deref(),
            ),
            next_id: 0,
            storage: if error.is_none() { storage } else { None },
            saved: saved.clone(),
            error,
            empty_projects_open: true,
            sessions,
            scroll: PanelScroll::default(),
            tooltips: Rc::default(),
            focus: cx.focus_handle(),
            switcher: None,
            server_list: Default::default(),
            _clicks: None,
            _server_projects: None,
        };
        for project in saved.projects {
            let selected = saved
                .selection
                .as_ref()
                .filter(|selection| selection.project == project.path)
                .cloned();
            let activate = selected.is_some();
            view.add_path(project.path, true, activate, selected, window, cx);
        }
        if let Some(endpoint) = endpoint {
            view.add_url(endpoint, window, cx);
        }
        view._server_projects = Some(view.watch_server_projects(window, cx));
        view._clicks = clicks.map(|clicks| {
            cx.spawn_in(window, async move |view, cx| {
                while let Ok(target) = clicks.recv().await {
                    let _ = view.update_in(cx, |view, window, cx| {
                        if target == "permissions" {
                            crate::permissions::show(cx);
                            cx.activate(true);
                            window.activate_window();
                            return;
                        }
                        if let Some((path, task)) = crate::notifications::target(&target)
                            && let Some(entry) = view.projects.iter().find(|entry| {
                                entry
                                    .path
                                    .as_ref()
                                    .is_some_and(|repo| repo.to_string_lossy() == path)
                            })
                        {
                            let id = entry.id;
                            let project = entry.view.clone();
                            project.update(cx, |view, cx| {
                                view.pending_notification = Some(task);
                                view.select_notification(window, cx);
                            });
                            view.activate(id, window, cx);
                            cx.activate(true);
                            window.activate_window();
                        }
                    });
                }
            })
        });
        view.focus_empty(window, cx);
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        App::on_action(cx, move |target: &workbench::RevealSettledTask, cx| {
            let target = target.clone();
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ =
                        owner.update(cx, |view, cx| {
                            let Some(entry) = view.projects.iter().find(|entry| {
                                entry.view.read(cx).endpoint.url() == target.endpoint
                            }) else {
                                return;
                            };
                            let id = entry.id;
                            entry.view.update(cx, |project, cx| {
                                project.open_workspace_report(&target.task, window, cx);
                            });
                            view.commit_selection(id, window, cx);
                            cx.activate(true);
                            window.activate_window();
                        });
                });
            });
        });
        Self::menu_actions(window, cx);
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        App::on_action(cx, move |action: &workbench::ManageProject, cx| {
            let action = action.clone();
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        if action.operation == "open" {
                            view.pick_project(window, cx);
                            return;
                        }
                        if action.operation == "start" {
                            view.start_server(false, window, cx);
                            return;
                        }
                        let Some(id) = view
                            .projects
                            .iter()
                            .find(|entry| entry.view.read(cx).endpoint.url() == action.endpoint)
                            .map(|entry| entry.id)
                        else {
                            return;
                        };
                        match action.operation.as_str() {
                            "close" => view.close_project(id, window, cx),
                            "restart" => view.restart(id, false, true, window, cx),
                            _ => {}
                        }
                    });
                });
            });
        });
        cx.on_app_quit(|view, _| {
            view.flush_pending_save();
            async {}
        })
        .detach();
        view
    }

    fn flush_pending_save(&self) {
        if let Some(path) = self.storage.as_deref() {
            flush_pending_panel_save(path);
        }
    }

    fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self
            .projects
            .iter()
            .filter_map(|entry| entry.view.read(cx).state.as_ref())
            .map(project_store::busy_count)
            .sum::<usize>();
        if count == 0 || !crate::app_lifecycle::Preferences::load().confirm_quit {
            self.flush_pending_save();
            cx.quit();
            return;
        }
        self.quit_count = Some(count);
        self.quit_dont_ask = false;
        self.quit_focus.focus(window, cx);
        cx.notify();
    }

    fn cancel_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quit_count = None;
        if let Some(project) = self.active() {
            project.update(cx, |project, cx| project.focus_terminal(window, cx));
        } else {
            self.focus_empty(window, cx);
        }
        cx.notify();
    }

    fn quit_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(count) = self.quit_count else {
            return div().into_any_element();
        };
        let checkbox_owner = cx.weak_entity();
        gpui_cn::Dialog::new("quit-confirmation").open(true).w(px(360.)).title("Quit Treadle?")
            .track_focus(&self.quit_focus)
            .child(div().flex().flex_col().gap(px(SPACE_3))
                .child(format!("{count} agents are working. Quitting pauses them; they continue when you reopen Treadle."))
                .child(gpui_kit::base::Checkbox::new("quit-dont-ask").checked(self.quit_dont_ask).accessibility_label("Don't ask again").h(px(ROW)).flex().items_center().gap(px(SPACE_2))
                    .child(div().size(px(ICON)).border_1().border_color(rgb(MUTED)).flex().items_center().justify_center().when(self.quit_dont_ask,|indicator|indicator.child(gpui_cn::Icon::from(assets::IconName::Check).size(px(SMALL_TEXT)))))
                    .child("Don't ask again")
                    .on_change(move |checked,_,_,cx| {let _=checkbox_owner.update(cx,|view,cx|{view.quit_dont_ask=checked==gpui_kit::base::CheckboxState::Checked;cx.notify();});})))
            .footer(div().flex().justify_end().gap(px(SPACE_2))
                .child(Button::new("cancel-quit").ghost().label("Cancel").on_click(cx.listener(|view,_,window,cx| {
                    view.cancel_quit(window,cx);
                })))
                .child(Button::new("confirm-quit").primary().label("Quit").on_click(cx.listener(|view,_,_,cx| {
                    if view.quit_dont_ask {
                        let mut preferences=crate::app_lifecycle::Preferences::load(); preferences.confirm_quit=false;
                        if let Err(error)=preferences.save() {view.error=Some(error);view.quit_count=None;cx.notify();return;}
                    }
                    view.flush_pending_save();
                    cx.quit();
                }))))
            .on_open_change({let owner=cx.weak_entity();move |open,window,cx| {if !open {let _=owner.update(cx,|view,cx| {view.cancel_quit(window,cx);});}}})
            .into_any_element()
    }

    fn listen<A: Action>(
        window: &Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        let action = Rc::new(action);
        App::on_action(cx, move |_: &A, cx| {
            let owner = owner.clone();
            let action = action.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    window.activate_window();
                    let _ = owner.update(cx, |view, cx| action(view, window, cx));
                });
            });
        });
    }

    fn menu_actions(window: &Window, cx: &mut Context<Self>) {
        use crate::menu_bar::*;
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        App::on_action(cx, move |_: &NextNeedingYou, cx| {
            if cx.active_window() != Some(handle) {
                return;
            }
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |view, cx| view.next_needing_you(window, cx));
                });
            });
        });
        let owner = cx.weak_entity();
        App::on_action(cx, move |_: &GoToWorkspace, cx| {
            if cx.active_window() != Some(handle) {
                return;
            }
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.open_switcher(switcher::Scope::All, window, cx)
                    });
                });
            });
        });
        Self::listen::<Quit>(window, cx, |view, window, cx| view.request_quit(window, cx));
        Self::listen::<OpenProject>(window, cx, |view, window, cx| view.pick_project(window, cx));
        Self::listen::<NewWorkspace>(window, cx, |view, window, cx| {
            if let Some(project) = view.active() {
                project.update(cx, |project, cx| {
                    if project.state.is_some() {
                        project.open_workspace_form(window, cx);
                    } else {
                        project.command_error = Some("Wait for the project to connect.".into());
                        cx.notify();
                    }
                });
            } else {
                view.error = Some("Open a project to create a workspace.".into());
                cx.notify();
            }
        });
        Self::listen::<NewShell>(window, cx, |view, window, cx| {
            if let Some(project) = view.active() {
                project.update(cx, |project, cx| {
                    project.new_shell(project.selected.clone(), window, cx)
                });
            }
        });
        Self::listen::<CloseTab>(window, cx, |view, window, cx| {
            if let Some(project) = view.active() {
                project.update(cx, |project, cx| project.close_active_tab(window, cx));
            }
        });
        Self::listen::<CloseProject>(window, cx, |view, window, cx| {
            if let Some(id) = view.selected {
                view.request_close_project(id, window, cx);
            }
        });
        Self::listen::<ToggleProjects>(window, cx, |view, window, cx| {
            if let Some(project) = view.active() {
                project.update(cx, |project, cx| {
                    project.set_dock(Dock::Projects, !project.projects_open, window, cx)
                });
            } else {
                view.empty_projects_open = !view.empty_projects_open;
                cx.notify();
            }
        });
        Self::listen::<ToggleSpecs>(window, cx, |view, window, cx| {
            if let Some(project) = view.active() {
                project.update(cx, |project, cx| {
                    project.set_dock(Dock::Specs, !project.specs_open, window, cx)
                });
            }
        });
        Self::listen::<ToggleChanges>(window, cx, |view, window, cx| {
            if let Some(project) = view.active() {
                project.update(cx, |project, cx| {
                    project.set_dock(Dock::Changes, !project.changes_open, window, cx)
                });
            }
        });
        Self::listen::<ToggleSessions>(window, cx, |view, window, cx| {
            view.sessions
                .update(cx, |sessions, cx| sessions.toggle(window, cx));
            cx.notify();
        });
        Self::listen::<ShowDaemonLog>(window, cx, |view, _, cx| {
            let project = view.active();
            let path = project
                .as_ref()
                .and_then(|project| project.read(cx).log_path());
            if let Some(path) = path {
                cx.open_with_system(&path);
            } else if let Some(project) = project {
                project.update(cx, |project, cx| {
                    project.command_error = Some("No daemon log for the selected project.".into());
                    cx.notify();
                });
            } else {
                view.error = Some("No daemon log for the selected project.".into());
                cx.notify();
            }
        });
    }

    fn focus_empty(&self, window: &mut Window, _cx: &App) {
        if self.active().is_none() {
            let focus = self.focus.clone();
            window.on_next_frame(move |window, cx| focus.focus(window, cx));
        }
    }

    fn active(&self) -> Option<Entity<Project>> {
        self.projects
            .iter()
            .find(|entry| Some(entry.id) == self.selected)
            .map(|entry| entry.view.clone())
    }

    fn next_needing_you(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self
            .projects
            .iter()
            .flat_map(|entry| {
                entry
                    .view
                    .read(cx)
                    .state
                    .as_ref()
                    .map(|state| crate::workspaces::attention_targets(&entry.id.to_string(), state))
                    .unwrap_or_default()
            })
            .collect();
        let current = self
            .selected
            .and_then(|id| self.projects.iter().find(|entry| entry.id == id))
            .map(|entry| (entry.id.to_string(), entry.view.read(cx).selected.clone()));
        let next = crate::workspaces::next_attention(
            targets,
            current.as_ref().map(|(p, w)| (p.as_str(), w.as_str())),
        );
        if let Some(target) = next {
            if let Some(entry) = self
                .projects
                .iter()
                .find(|entry| entry.id.to_string() == target.project)
            {
                let id = entry.id;
                let project = entry.view.clone();
                self.commit_selection(id, window, cx);
                self.sessions.update(cx, |sessions, cx| sessions.close(cx));
                project.update(cx, |view, cx| {
                    view.open_workspace_for_need(&target.source, window, cx);
                });
            }
        } else {
            let at = Instant::now();
            self.attention_notice = Some(at);
            if let Some(project) = self.active() {
                project.update(cx, |view, cx| {
                    view.workspace_ui.attention_notice = Some(at);
                    cx.notify();
                });
            }
            cx.spawn_in(window, async move |view, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = view.update_in(cx, |view, _, cx| {
                    if view.attention_notice == Some(at) {
                        view.attention_notice = None;
                    }
                    for entry in &view.projects {
                        entry.view.update(cx, |project, cx| {
                            if project.workspace_ui.attention_notice == Some(at) {
                                project.workspace_ui.attention_notice = None;
                                cx.notify();
                            }
                        });
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn context(&self, id: u64, cx: &App) -> Option<ProjectContext> {
        self.projects
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| {
                let project = entry.view.read(cx);
                ProjectContext {
                    name: project
                        .state
                        .as_ref()
                        .map(|state| state.repo_name().to_owned())
                        .unwrap_or_else(|| {
                            entry
                                .path
                                .as_ref()
                                .and_then(|path| path.file_name())
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "Development daemon".into())
                        }),
                    endpoint: project.endpoint.clone(),
                    connection: project.connection,
                }
            })
    }

    fn create_entry(
        &mut self,
        path: Option<PathBuf>,
        persistent: bool,
        endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
        project.update(cx, |view, _| {
            view.path = path.clone();
            view.managed = true;
            view.presented = false;
        });
        self.projects.push(Entry {
            id,
            path,
            persistent,
            loading: true,
            error: None,
            attach_retries: 0,
            view: project,
            watches: Vec::new(),
            select_when_ready: false,
        });
        self.watch(id, window, cx);
        self.sync_sessions(cx);
        id
    }

    fn watch(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.projects.iter_mut().find(|entry| entry.id == id) else {
            return;
        };
        let observe = cx.observe_in(&entry.view, window, move |view, _, window, cx| {
            view.auto_start_server(window, cx);
            view.observe_home_visit(id, window, cx);
            view.persist(cx);
            view.sync_settings_projects(cx);
            cx.notify();
        });
        let events = cx.subscribe_in(
            &entry.view,
            window,
            move |view, _, event: &ProjectEvent, window, cx| match event {
                ProjectEvent::Selected => view.activate(id, window, cx),
                ProjectEvent::Close => view.request_close_project(id, window, cx),
                ProjectEvent::CheckUpdate => view.restart(id, false, false, window, cx),
                ProjectEvent::RestartUpdated => view.restart(id, true, false, window, cx),
                ProjectEvent::Sessions => {
                    view.sessions
                        .update(cx, |sessions, cx| sessions.toggle(window, cx));
                    cx.notify();
                }
                ProjectEvent::Initialize => view.begin_project_init(id, window, cx),
            },
        );
        let search = cx.subscribe_in(
            &entry.view,
            window,
            move |view, _, _: &switcher::SearchSettled, window, cx| {
                view.open_switcher(switcher::Scope::Settled(id), window, cx)
            },
        );
        entry.watches = vec![observe, events, search];
    }

    fn sync_sessions(&self, cx: &mut Context<Self>) {
        self.sync_settings_projects(cx);
        let sources = self
            .projects
            .iter()
            .map(|entry| (entry.id.to_string(), entry.view.read(cx).panels.clone()))
            .collect();
        self.sessions
            .update(cx, |view, cx| view.set_sources(sources, cx));
    }

    fn sync_settings_projects(&self, cx: &mut Context<Self>) {
        let projects = self
            .projects
            .iter()
            .filter(|entry| !entry.is_home())
            .filter_map(|entry| self.context(entry.id, cx))
            .collect();
        workbench::projects(projects, cx);
    }

    fn add_path(
        &mut self,
        path: PathBuf,
        persistent: bool,
        activate: bool,
        selection: Option<Selection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .projects
            .iter()
            .any(|entry| entry.path.as_ref() == Some(&path))
        {
            self.error = Some("That project is already open.".into());
            cx.notify();
            return;
        }
        let id = self.create_entry(
            Some(path.clone()),
            persistent,
            Endpoint::parse("http://127.0.0.1:9").unwrap(),
            window,
            cx,
        );
        self.projects
            .iter_mut()
            .find(|entry| entry.id == id)
            .unwrap()
            .select_when_ready = activate;
        if selection.is_some() {
            self.selected = Some(id);
        }
        let updates = crate::settings::background(move || project_store::open(&path));
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.attached(id, result, selection, window, cx)
                });
            }
        })
        .detach();
    }

    fn add_url(&mut self, endpoint: Endpoint, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.create_entry(None, false, endpoint.clone(), window, cx);
        self.projects
            .iter_mut()
            .find(|entry| entry.id == id)
            .unwrap()
            .select_when_ready = true;
        let updates = crate::settings::background(move || {
            daemon::hold_server_lease(&endpoint);
            let state: State = daemon::request_json(&endpoint, "GET", "/api/state", None)?;
            let repo = std::fs::canonicalize(&state.repo).map_err(|error| error.to_string())?;
            Ok(project_store::Attachment {
                endpoint,
                repo,
                marker: project_store::Marker {
                    project: None,
                    pid: 0,
                    port: 0,
                    socket: None,
                    build_id: state.build_id,
                },
                started: false,
                update: project_store::Update::Current,
            })
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.attached(id, result, None, window, cx)
                });
            }
        })
        .detach();
    }

    fn attached(
        &mut self,
        id: u64,
        result: Result<project_store::Attachment, String>,
        selection: Option<Selection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.projects.iter().position(|entry| entry.id == id) else {
            return;
        };
        self.projects[index].loading = false;
        match result {
            Ok(attachment) => {
                if let Some(other) = self
                    .projects
                    .iter()
                    .find(|entry| entry.id != id && entry.path.as_ref() == Some(&attachment.repo))
                    .map(|entry| entry.id)
                {
                    self.projects.remove(index);
                    self.error = Some("That project is already open.".into());
                    self.activate(other, window, cx);
                    self.sync_sessions(cx);
                    return;
                }
                if attachment.started {
                    eprintln!("Treadle: started project daemon {}", attachment.marker.pid);
                }
                let project =
                    cx.new(|cx| Project::new(attachment.endpoint, None, None, window, cx));
                project.update(cx, |view, _| {
                    view.daemon_update.enabled = attachment.marker.pid > 0;
                    view.daemon_update.attached(attachment.update);
                    view.path = Some(attachment.repo.clone());
                    if let Some(layout) = self.saved.layouts.get(&attachment.repo) {
                        view.panes = layout.clone();
                    }
                    if let Some(widths) = self.saved.panel_widths.get(&attachment.repo) {
                        view.panel_widths = *widths;
                    }
                    view.managed = true;
                    view.presented = false;
                    if let Some(options) = &self.fixture {
                        view.pending_notification = Some(options.select.clone());
                        if options.screen == "specs" {
                            view.specs_open = true;
                            view.changes_open = false;
                        }
                    }
                    if let Some(selection) = selection {
                        view.set_selection(selection.workspace);
                        view.restore_tab = selection.tab;
                    }
                });
                self.projects[index].path = Some(attachment.repo);
                self.projects[index].view = project;
                self.projects[index].error = None;
                self.projects[index].attach_retries = 0;
                self.watch(id, window, cx);
                self.sync_sessions(cx);
                if self.projects[index].select_when_ready {
                    self.projects[index].select_when_ready = false;
                    self.activate(id, window, cx);
                } else if self.selected == Some(id) {
                    self.activate(id, window, cx);
                }
            }
            Err(error) => {
                self.projects[index].view.update(cx, |view, cx| {
                    view.daemon_update.restarting = false;
                    view.daemon_update.failed = true;
                    view.command_error = Some(error.clone());
                    cx.notify();
                });
                let unattached = !self.projects[index].view.read(cx).endpoint.is_local();
                let should_retry = self.fixture.is_none()
                    && self.projects[index].path.is_some()
                    && unattached
                    && is_transient_attach_error(&error)
                    && self.projects[index].attach_retries < 10;
                self.projects[index].error = Some(error);
                if should_retry {
                    let attempt = self.projects[index].attach_retries;
                    self.projects[index].attach_retries = attempt.saturating_add(1);
                    let delay = Duration::from_secs((2u64 << attempt.min(3)).min(15));
                    cx.spawn_in(window, async move |view, cx| {
                        cx.background_executor().timer(delay).await;
                        let _ = view.update_in(cx, |view, window, cx| {
                            let still_failed = view.projects.iter().any(|entry| {
                                entry.id == id
                                    && !entry.loading
                                    && entry.error.is_some()
                                    && !entry.view.read(cx).endpoint.is_local()
                            });
                            if still_failed {
                                view.restart(id, false, false, window, cx);
                            }
                        });
                    })
                    .detach();
                }
            }
        }
        self.persist(cx);
        self.follow_server_projects(window, cx);
        cx.notify();
    }

    /// Start server, from the status bar, the ⋯ menu, Settings or the single
    /// automatic start: `ensure_machine()`, then reattach every open project.
    fn start_server(&mut self, automatic: bool, window: &mut Window, cx: &mut Context<Self>) {
        let machine = self
            .projects
            .first()
            .map(|entry| entry.view.read(cx).endpoint.machine());
        if machine
            .as_ref()
            .is_some_and(|machine| !daemon::begin_server_start(machine))
        {
            return;
        }
        // The title and the sidebar read the start from each project's
        // server snapshot. Take it now, so an automatic start shows in the
        // frame after the stop instead of a watchdog tick later.
        for entry in &self.projects {
            entry.view.update(cx, |view, cx| {
                if view
                    .daemon_update
                    .observe_server(daemon::server_status(&view.endpoint))
                {
                    cx.notify();
                }
            });
        }
        let started = crate::settings::background(project_store::start_server);
        cx.spawn_in(window, async move |view, cx| {
            let result = match started.recv().await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(line)) => Err(line),
                Err(_) => Err("The server start was interrupted.".into()),
            };
            let _ = view.update_in(cx, |view, window, cx| {
                if let Some(machine) = &machine {
                    daemon::finish_server_start(machine, result.clone(), automatic);
                }
                if result.is_ok() {
                    let ids: Vec<_> = view
                        .projects
                        .iter()
                        .filter(|entry| entry.path.is_some())
                        .map(|entry| entry.id)
                        .collect();
                    for id in ids {
                        view.restart(id, false, false, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn auto_start_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .projects
            .iter()
            .any(|entry| daemon::take_server_auto_start(&entry.view.read(cx).endpoint))
        {
            self.start_server(true, window, cx);
        }
    }

    fn restart(
        &mut self,
        id: u64,
        force: bool,
        idle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.projects.iter_mut().find(|entry| entry.id == id) else {
            return;
        };
        let Some(path) = entry.path.clone() else {
            return;
        };
        if entry.loading {
            return;
        };
        entry.loading = true;
        entry.error = None;
        entry.view.update(cx, |view, cx| {
            view.daemon_update.restarting = true;
            cx.notify();
        });
        let selection = {
            let project = entry.view.read(cx);
            Some(Selection {
                project: path.clone(),
                workspace: project.selected.clone(),
                tab: project
                    .tabs
                    .get(&project.selected)
                    .and_then(|tabs| tabs.selected.clone()),
            })
        };
        let updates = crate::settings::background(move || {
            if idle {
                project_store::restart_idle(&path)
            } else if force {
                project_store::restart_updated(&path)
            } else {
                project_store::open(&path)
            }
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.attached(id, result, selection, window, cx)
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn activate(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == Some(id)
            && self.context(id, cx).is_some_and(|context| {
                context.endpoint == cx.global::<workbench::Workbench>().endpoint
            })
        {
            self.commit_selection(id, window, cx);
            return;
        }
        let context = self.context(id, cx);
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        workbench::switch_project(
            context,
            move |cx| {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, move |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| view.commit_selection(id, window, cx));
                    });
                });
            },
            cx,
        );
    }

    fn commit_selection(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.projects.iter().any(|entry| entry.id == id) {
            return;
        }
        let retry_unattached = self.projects.iter().any(|entry| {
            entry.id == id
                && entry.error.is_some()
                && !entry.loading
                && entry.path.is_some()
                && !entry.view.read(cx).endpoint.is_local()
        });
        if retry_unattached {
            self.restart(id, false, false, window, cx);
        }
        self.selected = Some(id);
        self.observe_home_visit(id, window, cx);
        for entry in &self.projects {
            entry.view.update(cx, |project, cx| {
                project.workspace_ui.seen_dwell.reset();
                project.presented = entry.id == id;
                project.refresh(window, cx);
                cx.notify();
            });
        }
        workbench::selected(self.context(id, cx), cx);
        if let Some(options) = self.fixture.take() {
            match options.screen.as_str() {
                "settings" | "memory" => workbench::show_fixture_settings(options, cx),
                "permissions" => crate::permissions::show(cx),
                "quit" => {
                    cx.spawn_in(window, async move |view, cx| {
                        for _ in 0..100 {
                            cx.background_executor()
                                .timer(Duration::from_millis(100))
                                .await;
                            let ready = view
                                .update_in(cx, |view, window, cx| {
                                    let count = view
                                        .projects
                                        .iter()
                                        .filter_map(|entry| entry.view.read(cx).state.as_ref())
                                        .map(project_store::busy_count)
                                        .sum::<usize>();
                                    if count >= 2 {
                                        view.request_quit(window, cx);
                                        true
                                    } else {
                                        false
                                    }
                                })
                                .unwrap_or(true);
                            if ready {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                _ => {}
            }
        }
        self.sessions.update(cx, |view, cx| view.close(cx));
        if let Some(project) = self.active() {
            project.update(cx, |project, cx| project.focus_terminal(window, cx));
        }
        self.persist(cx);
        cx.notify();
    }

    fn request_close_project(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.projects.iter().find(|entry| entry.id == id) else {
            return;
        };
        let message = entry.view.read(cx).state.as_ref().and_then(|state| {
            crate::workspaces::project_close_warning(
                state.repo_name(),
                state
                    .workspaces()
                    .filter(|task| {
                        task.agent_running()
                            && crate::workspaces::agent_close_warning(task).is_some()
                    })
                    .count(),
            )
        });
        if let Some(message) = message {
            let answer = window.prompt(
                PromptLevel::Warning,
                &message,
                None,
                &["Cancel", "Close project"],
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(1) {
                    let _ =
                        view.update_in(cx, |view, window, cx| view.close_project(id, window, cx));
                }
            })
            .detach();
        } else {
            self.close_project(id, window, cx);
        }
    }

    fn close_project(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .projects
            .iter()
            .any(|entry| entry.id == id && entry.is_home())
        {
            self.show_home(None, window, cx);
            return;
        }
        if let Some(path) = self
            .projects
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.path.clone())
        {
            self.server_list.closed_here(path);
        }
        if self.selected != Some(id) {
            if let Some(entry) = self.projects.iter().find(|entry| entry.id == id) {
                let endpoint = entry.view.read(cx).endpoint.clone();
                workbench::cancel_switch_to(&endpoint, cx);
                project_store::close(&endpoint);
            }
            self.projects.retain(|entry| entry.id != id);
            self.sync_sessions(cx);
            self.persist(cx);
            cx.notify();
            return;
        }
        let next = self
            .projects
            .iter()
            .find(|entry| entry.id != id)
            .map(|entry| entry.id);
        let context = next.and_then(|id| self.context(id, cx));
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        workbench::switch_project(
            context,
            move |cx| {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, move |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            if let Some(entry) = view.projects.iter().find(|entry| entry.id == id) {
                                project_store::close(&entry.view.read(cx).endpoint);
                            }
                            view.projects.retain(|entry| entry.id != id);
                            view.selected = next;
                            view.sync_sessions(cx);
                            if let Some(next) = next {
                                view.commit_selection(next, window, cx);
                            } else {
                                workbench::selected(None, cx);
                                view.focus_empty(window, cx);
                                view.persist(cx);
                                cx.notify();
                            }
                        });
                    });
                });
            },
            cx,
        );
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        let projects = self
            .projects
            .iter()
            .filter_map(|entry| entry.path.clone().map(|path| (path, entry.persistent)));
        let selection = self
            .projects
            .iter()
            .find(|entry| Some(entry.id) == self.selected)
            .and_then(|entry| {
                entry.path.clone().map(|path| {
                    let view = entry.view.read(cx);
                    Selection {
                        project: path,
                        workspace: view.selected.clone(),
                        tab: view
                            .tabs
                            .get(&view.selected)
                            .and_then(|tabs| tabs.selected.clone()),
                    }
                })
            });
        let mut saved = Saved::attached(projects, selection);
        for entry in &self.projects {
            if entry.persistent
                && let Some(path) = &entry.path
            {
                let view = entry.view.read(cx);
                if view.state.is_some() {
                    saved.layouts.insert(path.clone(), view.panes.clone());
                    saved.panel_widths.insert(path.clone(), view.panel_widths);
                } else if let Some(layout) = self.saved.layouts.get(path) {
                    saved.layouts.insert(path.clone(), layout.clone());
                    if let Some(widths) = self.saved.panel_widths.get(path) {
                        saved.panel_widths.insert(path.clone(), *widths);
                    }
                }
            }
        }
        if saved != self.saved {
            let widths_only = only_panel_widths_changed(&self.saved, &saved);
            self.saved = saved.clone();
            if let Some(path) = self.storage.clone() {
                if widths_only {
                    if queue_pending_panel_save(&path, saved) {
                        cx.spawn(async move |_, cx| {
                            loop {
                                let Some(seen_gen) = peek_pending_panel_gen(&path) else {
                                    return;
                                };
                                cx.background_executor()
                                    .timer(PANEL_WIDTH_SAVE_DEBOUNCE)
                                    .await;
                                match poll_pending_panel_save(&path, seen_gen) {
                                    PendingPoll::Done => return,
                                    PendingPoll::Reschedule => continue,
                                    PendingPoll::Flush(saved, write_gen) => {
                                        let path = path.clone();
                                        cx.background_executor()
                                            .spawn(async move {
                                                write_saved_ordered(&path, &saved, write_gen);
                                            })
                                            .await;
                                        return;
                                    }
                                }
                            }
                        })
                        .detach();
                    }
                } else {
                    cancel_pending_panel_save(&path);
                    write_saved_ordered(&path, &saved, next_write_gen());
                }
            }
        }
    }

    fn pick_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open project".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = result.await
                && let Some(path) = paths.into_iter().next()
            {
                let resolve = crate::settings::background(move || project_store::resolve(&path));
                if let Ok(result) = resolve.recv().await {
                    let _ = view.update_in(cx, |view, window, cx| match result {
                        Ok((path, git)) => {
                            view.error = None;
                            if view
                                .projects
                                .iter()
                                .any(|entry| entry.path.as_ref() == Some(&path))
                            {
                                view.error = Some("That project is already open.".into());
                                cx.notify();
                            } else if git {
                                view.add_path(path, true, true, None, window, cx);
                            } else {
                                view.begin_init(path, None, window, cx);
                            }
                        }
                        Err(error) => {
                            view.error = Some(error);
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = div().child(self.home_tree(window, cx));
        for entry in self.projects.iter().filter(|entry| !entry.is_home()) {
            let project = entry.view.clone();
            let error = entry.error.as_deref();
            let row = project.update(cx, |project, cx| {
                project.project_tree_with(error, window, cx)
            });
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("project-{}", entry.id)))
                    .child(row),
            );
        }
        if self.projects.iter().all(Entry::is_home) {
            rows = rows.child(project_empty::sidebar());
        }
        let bounds: Vec<_> = self
            .projects
            .iter()
            .map(|entry| entry.view.read(cx).sidebar_bounds.clone())
            .collect();
        div()
            .id("all-projects-panel")
            .relative()
            .w_full()
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .on_hover(cx.listener(|view, _, window, cx| {
                for entry in &view.projects {
                    entry
                        .view
                        .update(cx, |project, cx| project.update_sidebar_pointer(window, cx));
                }
            }))
            .child(
                header("Projects")
                    .children(
                        self.error
                            .clone()
                            .map(|error| crate::ui::kit::ErrorMark::new("projects-error", error)),
                    )
                    .child(div().flex_1())
                    .child(icon_button(
                        "open-project",
                        IconName::Plus,
                        "Open project…",
                        &self.tooltips,
                        cx.listener(|view, _, window, cx| view.pick_project(window, cx)),
                    ))
                    .child(icon_button(
                        "hide-projects",
                        IconName::PanelLeftClose,
                        "Hide Projects",
                        &self.tooltips,
                        cx.listener(|view, _, window, cx| {
                            if let Some(project) = view.active() {
                                project.update(cx, |project, cx| {
                                    project.set_dock(Dock::Projects, false, window, cx)
                                });
                            } else {
                                view.empty_projects_open = false;
                                cx.notify();
                            }
                        }),
                    )),
            )
            .child(scroll_view(
                "all-projects-scroll".into(),
                &self.scroll,
                rows,
            ))
            .child(
                canvas(
                    move |rect, _, _| {
                        for bounds in &bounds {
                            bounds.set(Some(rect));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

impl Drop for Attach {
    fn drop(&mut self) {
        self.flush_pending_save();
    }
}

impl Project {
    fn repo_path(&self) -> Option<&Path> {
        self.path
            .as_deref()
            .or_else(|| self.state.as_ref().map(|state| Path::new(&state.repo)))
    }

    fn log_path(&self) -> Option<PathBuf> {
        crate::menu_bar::daemon_log(self.repo_path()?)
    }

    pub(super) fn menu_context(&self, sessions_open: bool) -> crate::menu_bar::MenuContext {
        let task = self
            .state
            .as_ref()
            .and_then(|state| state.workspace(&self.selected));
        crate::menu_bar::MenuContext {
            project: true,
            git: self.state.as_ref().is_some_and(|state| state.git),
            new_shell: task.is_some_and(|task| {
                self.terminal_choice_enabled(task, crate::workspaces::AddTerminalAction::Shell)
            }),
            close_tab: self
                .tabs
                .get(&self.selected)
                .and_then(|tabs| tabs.selected.as_ref().and_then(|id| tabs.get(id)))
                .is_some_and(|tab| !tab.closing),
            log: self
                .repo_path()
                .is_some_and(crate::menu_bar::has_daemon_log_cached),
            projects_open: self.projects_open,
            specs_open: self.specs_open,
            changes_open: self.changes_open,
            sessions_open,
        }
    }
}

impl Render for Attach {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active();
        let projects_open = active
            .as_ref()
            .map_or(self.empty_projects_open, |view| view.read(cx).projects_open);
        let projects_width = active.as_ref().map_or(PROJECT_WIDTH, |view| {
            let project = view.read(cx);
            project
                .panel_widths
                .effective(
                    window.viewport_size().width.into(),
                    projects_open,
                    project.specs_open || project.changes_open,
                    project
                        .panes
                        .tree
                        .minimum((
                            project.pane_minimum.width.into(),
                            project.pane_minimum.height.into(),
                        ))
                        .0,
                )
                .0
        });
        let sessions_open = self.sessions.read(cx).opened;
        let menu_context = active.as_ref().map_or(
            crate::menu_bar::MenuContext {
                projects_open,
                sessions_open,
                ..Default::default()
            },
            |view| view.read(cx).menu_context(sessions_open),
        );
        crate::menu_bar::refresh(menu_context, cx);
        let mut body = div()
            .relative()
            .size_full()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT));
        body = body
            .key_context("TreadleWorkbench")
            .on_action(cx.listener(|view, _: &OpenProject, window, cx| {
                view.pick_project(window, cx);
            }))
            .on_action(cx.listener(|view, _: &NewShell, window, cx| {
                if let Some(project) = view.active() {
                    project.update(cx, |project, cx| {
                        project.new_shell(project.selected.clone(), window, cx)
                    });
                }
            }))
            .on_action(cx.listener(|view, _: &CloseTab, window, cx| {
                if let Some(project) = view.active() {
                    project.update(cx, |project, cx| project.close_active_tab(window, cx));
                }
            }));
        if let Some(project) = active {
            body = body.child(project);
        } else {
            body = body.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(window_chrome::title_bar("Home", None, &self.tooltips))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .ml(px(if projects_open { projects_width } else { 0. }))
                            .flex()
                            .flex_col()
                            .child(self.home_page(window, cx)),
                    )
                    .child(window_chrome::status_bar(
                        div()
                            .text_color(rgb(MUTED))
                            .px(px(SPACE_2))
                            .children(self.attention_notice.map(|_| "Nothing needs you")),
                        cx.listener(|view, _, window, cx| {
                            view.sessions
                                .update(cx, |sessions, cx| sessions.toggle(window, cx));
                            cx.notify();
                        }),
                    )),
            );
        }
        if projects_open {
            body = body.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(TITLE_HEIGHT))
                    .bottom(px(STATUS_HEIGHT))
                    .w(px(projects_width))
                    .child(self.sidebar(window, cx)),
            );
        } else {
            for entry in &self.projects {
                entry.view.read(cx).sidebar_bounds.set(None);
            }
        }
        if self.sessions.read(cx).opened {
            body = body.child(
                deferred(
                    div()
                        .absolute()
                        .left(px(if projects_open { projects_width } else { 0. }))
                        .right_0()
                        .top(px(TITLE_HEIGHT))
                        .bottom(px(STATUS_HEIGHT))
                        .child(self.sessions.clone()),
                )
                .with_priority(100),
            );
        }
        body.children(self.switcher_popup(window, cx))
            .child(self.quit_dialog(cx))
            .child(self.init_popup(cx))
            .child(self.permissions.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{TestAppContext, base::Root};

    #[test]
    fn only_panel_widths_changed_distinguishes_width_and_structural_edits() {
        let repo = PathBuf::from("/repo");
        let mut base = Saved::attached(std::iter::once((repo.clone(), true)), None);
        base.panel_widths.insert(
            repo.clone(),
            crate::panel_widths::PanelWidths {
                projects: 220.,
                inspector: 320.,
            },
        );
        let mut width_only = base.clone();
        width_only.panel_widths.insert(
            repo.clone(),
            crate::panel_widths::PanelWidths {
                projects: 260.,
                inspector: 320.,
            },
        );
        assert!(only_panel_widths_changed(&base, &width_only));
        assert!(!only_panel_widths_changed(&base, &base));

        let mut with_selection = width_only.clone();
        with_selection.selection = Some(Selection {
            project: repo,
            workspace: "root".into(),
            tab: None,
        });
        assert!(!only_panel_widths_changed(&base, &with_selection));
    }

    #[gpui_kit::test]
    fn panel_width_resize_is_debounced_and_flushes_on_debounce_or_drop(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!(
            "treadle-project-window-debounce-{}-{}",
            std::process::id(),
            crate::workspace_report::now_ms()
        ));
        let storage = dir.join("projects.json");
        let repo = PathBuf::from("/fixture/debounce-repo");
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            workbench::init(endpoint.clone(), cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let captured = slot.clone();
        let storage_for_view = storage.clone();
        let repo_for_view = repo.clone();
        let window = cx.open_window(size(px(1200.), px(800.)), move |window, cx| {
            let attach = cx.new(|cx| {
                let mut view = Attach {
                    attention_notice: None,
                    permissions: cx.new(|cx| crate::permissions::Setup::new(window, cx)),
                    fixture: None,
                    init_dialog: None,
                    init_generation: 0,
                    quit_count: None,
                    quit_dont_ask: false,
                    quit_focus: cx.focus_handle(),
                    projects: Vec::new(),
                    selected: None,
                    home: home::Home::default(),
                    next_id: 0,
                    storage: Some(storage_for_view.clone()),
                    saved: Saved::default(),
                    error: None,
                    empty_projects_open: true,
                    sessions: cx.new(crate::monitor::Sessions::new),
                    scroll: PanelScroll::default(),
                    tooltips: Rc::default(),
                    focus: cx.focus_handle(),
                    switcher: None,
                    server_list: Default::default(),
                    _clicks: None,
                    _server_projects: None,
                };
                let id = view.create_entry(
                    Some(repo_for_view.clone()),
                    true,
                    endpoint.clone(),
                    window,
                    cx,
                );
                let entry = view.projects.iter_mut().find(|e| e.id == id).unwrap();
                entry.loading = false;
                entry.view.update(cx, |project, _| {
                    let mut state = super::test_support::state(vec![], vec![]);
                    state.repo = repo_for_view.to_string_lossy().into_owned();
                    project.state = Some(state);
                });
                // Structural persist writes immediately.
                view.persist(cx);
                view
            });
            captured.replace(Some(attach.clone()));
            Root::new(attach, window, cx)
        });
        let attach = slot.borrow_mut().take().unwrap();
        assert!(storage.is_file(), "initial structural persist must write immediately");

        // Remove the file so we can prove drag updates do not write synchronously.
        std::fs::remove_file(&storage).unwrap();
        let project = attach.read_with(cx, |view, _| view.projects[0].view.clone());
        for width in [260., 280., 300., 340.] {
            project.update(cx, |project, cx| {
                project.panel_widths.projects = width;
                cx.notify();
            });
        }
        cx.run_until_parked();
        assert!(
            !storage.exists(),
            "panel_widths-only changes must not write synchronously during drag"
        );

        // After the 250ms debounce window, the final width is written on the background executor.
        cx.executor().advance_clock(PANEL_WIDTH_SAVE_DEBOUNCE);
        cx.run_until_parked();
        assert!(storage.is_file(), "debounced panel_widths save should flush after 250ms");
        let saved = Saved::load(&storage).unwrap();
        assert_eq!(saved.panel_widths[&repo].projects, 340.);

        // Another drag followed by explicit flush writes the latest width immediately.
        std::fs::remove_file(&storage).unwrap();
        project.update(cx, |project, cx| {
            project.panel_widths.projects = 390.;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!storage.exists());
        attach.read_with(cx, |view, _| view.flush_pending_save());
        assert!(storage.is_file());
        let saved = Saved::load(&storage).unwrap();
        assert_eq!(saved.panel_widths[&repo].projects, 390.);

        let _ = window;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_attach_errors_are_detected_for_auto_retry() {
        assert!(is_transient_attach_error(
            "/api/state: Treadle's daemon took more than 2s to answer; retrying"
        ));
        assert!(is_transient_attach_error(
            "/api/projects: Treadle's daemon isn't running"
        ));
        assert!(is_transient_attach_error("Connection refused"));
        assert!(!is_transient_attach_error("not a git repository"));
        assert!(!is_transient_attach_error("Permission denied"));
    }
}
