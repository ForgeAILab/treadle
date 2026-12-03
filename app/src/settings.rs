//! Profile setup and project settings; native recipe content stays read only.

use crate::{
    daemon::{self, Endpoint},
    theme::*,
};
use gpui_cn::{
    Button, Input, InputEvent, InputState, SelectEntry, SelectEvent, SelectItem, SelectState,
    Switch, Textarea, TextareaState,
};
use gpui_kit::Role as AccessibleRole;
use gpui_kit::{base::Disableable as _, prelude::FluentBuilder as _, *};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

mod merge_model;
mod model;
pub use merge_model::*;
mod number;
mod profile_editor;
mod recovery;
mod rows;

#[path = "../../src/worktrees.rs"]
mod worktrees;

mod live;
mod loading;
mod pages;
mod search;
mod settled;
mod terminal;
use loading::{Loaded, Part};
pub use model::*;
use pages::Page;
use pages::monitor::{parse_max_workers, parse_timer};
use pages::profiles::profile_display_name;
use pages::skills::AgentSkills;
use pages::workspaces::parse_setup_timeout;
use profile_editor::{ProfileEdit, ProfileEditor, profile_name_error};
pub(crate) use rows::setting_row_labelled;
use rows::{
    error_frame, error_mark, metadata, row_text, settings_select, source_tag, validated_input,
};

#[cfg(test)]
pub(crate) fn tooltip_examples() -> Vec<String> {
    let mut labels = [None, Some(0), Some(3)]
        .map(pages::projects::restart_hint)
        .map(str::to_owned)
        .to_vec();
    for loading in [false, true] {
        for editing in [false, true] {
            labels.extend(pages::profiles::delete_reason(loading, editing).map(str::to_owned));
        }
    }
    labels
}

pub struct Settings {
    owner: WeakEntity<Self>,
    project_name: String,
    project_available: bool,
    app_scope: bool,
    project_root: Option<PathBuf>,
    storage: pages::workspaces::Storage,
    folder_error: Option<String>,
    picking_folder: bool,
    revealing_folder: bool,
    pending_switch: Option<PendingSwitch>,
    load_generation: u64,
    load_started: Option<Instant>,
    load_pending: BTreeSet<Part>,
    load_errors: BTreeMap<Part, String>,
    endpoint: Endpoint,
    baseline: Option<Config>,
    draft: Config,
    writer: live::Writer,
    presented: Config,
    row_errors: BTreeMap<String, String>,
    row_notes: BTreeMap<String, String>,
    recovery_busy: bool,
    watch_generation: Option<u64>,
    native: Vec<NativeProfile>,
    agents: Vec<crate::daemon::AgentChoice>,
    skills: Vec<AgentSkills>,
    skills_busy: bool,
    skills_error: Option<String>,
    skills_result: Option<String>,
    reviewer: Entity<SelectState<String>>,
    human_review: Entity<SelectState<String>>,
    merge_auto: Entity<SelectState<String>>,
    collision_mode: Entity<SelectState<String>>,
    collision_ignore: Entity<TextareaState>,
    merge_check_timeout: Entity<InputState>,
    merge_resolve_timeout: Entity<InputState>,
    merge_checks: Vec<pages::merge::CheckEditor>,
    merge_next_key: u64,
    project_picker: Entity<crate::picker::ScopeState>,
    project_picker_options: Vec<(String, String)>,
    project_picker_endpoint: String,
    models: Models,
    models_error: Option<String>,
    profile_errors: BTreeMap<String, String>,
    profile_delete: Option<(String, Instant)>,
    profile_focus: BTreeMap<String, (FocusHandle, FocusHandle)>,
    stuck: Entity<InputState>,
    lease_grace: Entity<InputState>,
    workers: Entity<InputState>,
    check_slots: Entity<InputState>,
    review_fix_rounds: Entity<InputState>,
    review_instructions: Entity<TextareaState>,
    hibernate: Entity<InputState>,
    setup_command: Entity<InputState>,
    run_command: Entity<InputState>,
    setup_timeout: Entity<InputState>,
    archive_limit: Entity<InputState>,
    hibernate_mode: Entity<SelectState<String>>,
    terminal_inputs: BTreeMap<String, Entity<InputState>>,
    terminal_selects: BTreeMap<String, Entity<SelectState<String>>>,
    terminal_palette: bool,
    terminal_fonts: Vec<String>,
    terminal_fonts_loaded: bool,
    all_fonts: bool,
    editor: Option<Entity<ProfileEditor>>,
    memory: Entity<crate::ui::memory_panel::Memory>,
    memory_editor: Option<Entity<crate::ui::memory_panel::NoteView>>,
    memory_endpoint: Option<Endpoint>,
    memory_generation: u64,
    native_detail: Option<NativeProfile>,
    launch_profile: Option<String>,
    launch_query: Option<String>,
    launch_note: Option<String>,
    launch_hibernation: bool,
    profile_changes: BTreeMap<String, (Option<String>, String, &'static str)>,
    error: Option<String>,
    load_state: ConfigLoad,
    testing_notification: bool,
    notification_result: Option<String>,
    page: Page,
    settled: settled::History,
    projects: Entity<pages::projects::Projects>,
    remote: Entity<pages::remote::Remote>,
    settled_search: Entity<InputState>,
    settled_query: String,
    scrolls: BTreeMap<Page, ScrollHandle>,
    pending_scroll: Option<(Page, Point<Pixels>)>,
    search: Entity<InputState>,
    query: String,
    collapsed: BTreeSet<Page>,
    nav_selection: (Page, Option<&'static str>),
    anchors: BTreeMap<(Page, &'static str), ScrollAnchor>,
    row_anchors: BTreeMap<String, ScrollAnchor>,
    focus: FocusHandle,
}

struct PendingSwitch {
    project: Option<crate::workbench::ProjectContext>,
    done: Box<dyn FnOnce(&mut App)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ConfigLoad {
    #[default]
    Idle,
    Loading,
    Failed {
        retry_on_connect: bool,
    },
}

impl ConfigLoad {
    fn start(&mut self) {
        *self = Self::Loading;
    }

    fn finish(&mut self, succeeded: bool, connected: bool) {
        *self = if succeeded {
            Self::Idle
        } else {
            Self::Failed {
                retry_on_connect: !connected,
            }
        };
    }

    fn busy(self) -> bool {
        matches!(self, Self::Loading)
    }

    fn reconnect(self, connected: bool) -> bool {
        connected
            && matches!(
                self,
                Self::Failed {
                    retry_on_connect: true
                }
            )
    }
}

impl Settings {
    pub fn new(endpoint: Endpoint, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let memory = cx.new(|cx| crate::ui::memory_panel::Memory::new(window, cx));
        cx.observe(&memory, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &memory,
            window,
            |view, _, event: &crate::ui::memory_panel::OpenNote, window, cx| {
                view.edit_note(event.note.clone(), event.user, window, cx);
            },
        )
        .detach();
        let projects = cx.new(|_| pages::projects::Projects::default());
        cx.observe(&projects, |_, _, cx| cx.notify()).detach();
        let remote = cx.new(|cx| pages::remote::Remote::new(endpoint.clone(), window, cx));
        cx.observe(&remote, |_, _, cx| cx.notify()).detach();
        crate::permissions::refresh(&endpoint, cx);
        cx.observe_global::<crate::permissions::Grants>(|_, cx| cx.notify())
            .detach();
        let lease_grace = cx.new(|cx| {
            InputState::new(window, cx).default_value(
                crate::app_lifecycle::Preferences::load()
                    .grace_seconds
                    .to_string(),
            )
        });
        cx.subscribe(&lease_grace, |view, input, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                match input.read(cx).value().parse::<u64>() {
                    Ok(seconds) if seconds <= 3600 => {
                        let mut preferences = crate::app_lifecycle::Preferences::load();
                        preferences.grace_seconds = seconds;
                        match preferences.save() {
                            Ok(()) => {
                                view.row_errors.remove("lease-grace");
                            }
                            Err(error) => {
                                view.row_errors.insert("lease-grace".into(), error);
                            }
                        }
                    }
                    _ => {
                        view.row_errors
                            .insert("lease-grace".into(), "Enter seconds from 0 to 3600".into());
                    }
                }
                cx.notify();
            }
        })
        .detach();

        let stuck = cx.new(|cx| InputState::new(window, cx));
        let workers = cx.new(|cx| InputState::new(window, cx));
        let review_fix_rounds = cx.new(|cx| InputState::new(window, cx));
        let review_instructions = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        cx.subscribe(&review_instructions, |view, _, event, cx| {
            if matches!(event, InputEvent::Blur) {
                view.commit_review_instructions(cx);
            } else if matches!(event, InputEvent::Change) {
                view.row_errors.remove("review-instructions");
                cx.notify();
            }
        })
        .detach();
        let hibernate = cx.new(|cx| InputState::new(window, cx));
        let setup_command =
            cx.new(|cx| InputState::new(window, cx).placeholder("No setup command"));
        let setup_timeout = cx.new(|cx| InputState::new(window, cx));
        let archive_limit = cx.new(|cx| InputState::new(window, cx));
        let run_command = cx.new(|cx| InputState::new(window, cx).placeholder("npm run dev"));
        cx.subscribe(&run_command, |view, _, event, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => view.commit_run(cx),
            InputEvent::Change => {
                view.row_errors.remove("workspace-run");
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings…"));
        let settled_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search settled tasks…"));
        cx.subscribe(&settled_search, |view, search, event, cx| {
            if matches!(event, InputEvent::Change) {
                view.settled_query = search.read(cx).value().to_string();
                view.scrolls[&Page::Settled].set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        })
        .detach();
        let reviewer = cx.new(|cx| {
            SelectState::new(Vec::<SelectItem<String>>::new(), cx)
                .with_search("Search profiles…", window, cx)
                .with_row_height(px(28.))
        });
        cx.subscribe(&reviewer, |view, _, event, cx| {
            if let SelectEvent::Changed(values) = event {
                let selected = values.first().filter(|value| !value.is_empty()).cloned();
                if selected.is_none() || selected == view.draft.review.profile {
                    return;
                }
                view.draft.review.profile = selected;
                view.profile_errors.clear();
                view.commit("review-profile", cx);
            }
        })
        .detach();
        let human_review = cx.new(|cx| {
            SelectState::new(
                [
                    ("off", "Off"),
                    ("after_agent", "After agent review"),
                    ("instead_of_agent", "Instead of agent review"),
                ]
                .map(|(value, label)| SelectItem::new(value.to_string(), label)),
                cx,
            )
            .with_selected(["off".to_string()])
        });
        cx.subscribe(&human_review, |view, _, event, cx| {
            if let SelectEvent::Changed(values) = event
                && let Some(value) = values.first()
                && ["off", "after_agent", "instead_of_agent"].contains(&value.as_str())
                && view.draft.review.human != *value
            {
                view.draft.review.human = value.clone();
                view.commit("review-human", cx);
            }
        })
        .detach();
        let merge_auto = cx.new(|cx| {
            SelectState::new(
                [
                    SelectItem::new("off".to_string(), "Off"),
                    SelectItem::new("land".to_string(), "Merge only"),
                    SelectItem::new("land_and_settle".to_string(), "Merge and settle"),
                ],
                cx,
            )
            .with_selected(["off".to_string()])
        });
        cx.subscribe(&merge_auto, |view, _, event, cx| {
            if let SelectEvent::Changed(values) = event
                && let Some(value) = values.first()
                && ["off", "land", "land_and_settle"].contains(&value.as_str())
                && view.draft.merge.auto != *value
            {
                view.draft.merge.auto = value.clone();
                view.commit("merge-auto", cx);
            }
        })
        .detach();
        let merge_check_timeout = cx.new(|cx| InputState::new(window, cx));
        let collision_mode = cx.new(|cx| {
            SelectState::new(
                [
                    SelectItem::new("off".to_owned(), "Off"),
                    SelectItem::new("show".to_owned(), "Show"),
                ],
                cx,
            )
            .with_selected(["show".to_owned()])
        });
        cx.subscribe(&collision_mode, |view, _, event, cx| {
            if let SelectEvent::Changed(values) = event
                && let Some(value) = values.first()
            {
                let mode = match value.as_str() {
                    "off" => model::collision_settings::Mode::Off,
                    _ => model::collision_settings::Mode::Show,
                };
                if view.draft.collisions.mode != mode {
                    view.draft.collisions.mode = mode;
                    view.commit("collisions-mode", cx);
                }
            }
        })
        .detach();
        let collision_ignore = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 5));
        cx.subscribe(&collision_ignore, |view, input, event, cx| {
            if matches!(event, InputEvent::Blur) {
                let patterns: Vec<_> = input
                    .read(cx)
                    .value()
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .map(str::to_owned)
                    .collect();
                if patterns != view.draft.collisions.ignore {
                    view.draft.collisions.ignore = patterns;
                    view.commit("collisions-ignore", cx);
                }
            } else if matches!(event, InputEvent::Change) {
                view.row_errors.remove("collisions-ignore");
                cx.notify();
            }
        })
        .detach();
        let check_slots = cx.new(|cx| InputState::new(window, cx));
        let merge_resolve_timeout = cx.new(|cx| InputState::new(window, cx));
        for (input, row) in [
            (&merge_check_timeout, "merge-check-timeout"),
            (&merge_resolve_timeout, "merge-resolve-timeout"),
        ] {
            cx.subscribe(input, move |view, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    view.commit_merge_timeout(row, cx);
                } else if matches!(event, InputEvent::Change) {
                    view.row_errors.remove(row);
                    cx.notify();
                }
            })
            .detach();
        }
        let project_picker =
            cx.new(|cx| crate::picker::ScopeState::new(vec![], String::new(), window, cx));
        cx.subscribe_in(&search, window, |view, search, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                view.query = search.read(cx).value().to_string();
                view.search_changed(window, cx);
            }
        })
        .detach();
        for (input, row) in [
            (&stuck, "Mark stuck after"),
            (&workers, "max-workers"),
            (&check_slots, "checks-max-parallel"),
            (&review_fix_rounds, "review-auto-fix-rounds"),
            (&hibernate, "Hibernate finished after"),
            (&setup_timeout, "worktree-setup-timeout"),
            (&archive_limit, "archive-limit"),
        ] {
            cx.subscribe_in(
                input,
                window,
                move |view, input, event, window, cx| match event {
                    InputEvent::Blur
                        if row == "review-auto-fix-rounds"
                            && input.read(cx).value().as_str()
                                == view.draft.review.auto_fix_rounds.to_string() => {}
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        view.commit_number(row, window, cx)
                    }
                    InputEvent::Change => {
                        let text = input.read(cx).value();
                        let clean = number::digits(&text);
                        if text.as_str() != clean {
                            input.update(cx, |input, cx| input.set_value(clean, window, cx));
                        }
                        view.row_errors.remove(row);
                        view.row_notes.remove(row);
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
        }
        cx.subscribe(&setup_command, |view, _, event, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => view.commit_setup(cx),
            InputEvent::Change => {
                view.row_errors.remove("worktree-setup");
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.observe_global_in::<crate::workbench::Workbench>(window, |view, window, cx| {
            if cx.global::<crate::workbench::Workbench>().projects_ready {
                view.project_available = !cx
                    .global::<crate::workbench::Workbench>()
                    .projects
                    .is_empty();
            }
            let projects = &cx.global::<crate::workbench::Workbench>().projects;
            if cx.global::<crate::workbench::Workbench>().projects_ready
                && !projects
                    .iter()
                    .any(|project| project.endpoint == view.endpoint)
            {
                if let Some(project) = projects.first().cloned() {
                    view.switch_project(Some(project), Box::new(|_| {}), window, cx);
                } else {
                    view.app_scope = true;
                    if !view.page.visible_in(true) {
                        view.select_page(Page::Skills, cx);
                    }
                    view.editor = None;
                    view.native_detail = None;
                }
            }
            if view.load_state.reconnect(view.connected(cx)) {
                view.load(window, cx);
            }
            if let Some(project) = view
                .open_projects(cx)
                .iter()
                .find(|project| project.endpoint == view.endpoint)
            {
                view.project_name = project.name.clone();
            }
            view.rebuild_project_picker(window, cx);
            cx.notify();
        })
        .detach();
        if cx.has_global::<crate::permissions::Grants>() {
            cx.observe_global::<crate::permissions::Grants>(|_, cx| cx.notify())
                .detach();
        }
        let focus = cx.focus_handle();
        search.update(cx, |search, cx| search.focus(window, cx));
        let scrolls: BTreeMap<_, _> = Page::ALL
            .into_iter()
            .map(|page| (page, ScrollHandle::new()))
            .collect();
        let anchors = Page::ALL
            .into_iter()
            .flat_map(|page| {
                let scroll = scrolls[&page].clone();
                page.sections()
                    .iter()
                    .map(move |&title| ((page, title), ScrollAnchor::for_handle(scroll.clone())))
            })
            .collect();
        let (writer, updates) = live::Writer::new();
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(update) = updates.recv().await {
                let _ = cx.update(|window, cx| {
                    view.update(cx, |view, cx| {
                        if let Some(config) = &update.saved
                            && cx.global::<crate::workbench::Workbench>().endpoint
                                == update.endpoint
                        {
                            crate::workbench::saved(config.scoped(false), cx);
                        }
                        if view.endpoint == update.endpoint {
                            if let Some(config) = view.writer.desired_scoped(
                                &view.endpoint,
                                view.page.config_global(view.app_scope),
                            ) {
                                view.baseline = Some(config.clone());
                                view.sync_committed(config, &update.row, window, cx);
                            }
                        }
                        cx.notify();
                    })
                });
            }
        })
        .detach();
        let settings = Self {
            owner: cx.weak_entity(),
            project_name: cx
                .global::<crate::workbench::Workbench>()
                .project_name
                .clone()
                .unwrap_or_default(),
            project_available: cx
                .global::<crate::workbench::Workbench>()
                .project_name
                .is_some(),
            app_scope: false,
            pending_switch: None,
            project_root: None,
            storage: Default::default(),
            folder_error: None,
            picking_folder: false,
            revealing_folder: false,
            load_generation: 0,
            load_started: None,
            load_pending: BTreeSet::new(),
            load_errors: BTreeMap::new(),
            endpoint,
            baseline: None,
            draft: Config::default(),
            writer,
            presented: Config::default(),
            row_errors: BTreeMap::new(),
            row_notes: BTreeMap::new(),
            recovery_busy: false,
            watch_generation: None,
            native: vec![],
            skills: vec![],
            skills_busy: false,
            skills_error: None,
            skills_result: None,
            reviewer,
            human_review,
            merge_auto,
            merge_check_timeout,
            check_slots,
            merge_resolve_timeout,
            merge_checks: Vec::new(),
            merge_next_key: 0,
            project_picker,
            project_picker_options: Vec::new(),
            project_picker_endpoint: String::new(),
            agents: Vec::new(),
            models: Models::default(),
            models_error: None,
            profile_errors: BTreeMap::new(),
            profile_delete: None,
            profile_focus: BTreeMap::new(),
            stuck,
            lease_grace,
            workers,
            review_fix_rounds,
            review_instructions,
            hibernate,
            setup_command,
            collision_mode,
            collision_ignore,
            run_command,
            setup_timeout,
            archive_limit,
            hibernate_mode: cx.new(|cx| SelectState::new(Vec::<SelectItem<String>>::new(), cx)),
            terminal_inputs: BTreeMap::new(),
            terminal_selects: BTreeMap::new(),
            terminal_palette: false,
            terminal_fonts: Vec::new(),
            terminal_fonts_loaded: false,
            all_fonts: false,
            editor: None,
            memory,
            memory_editor: None,
            memory_endpoint: None,
            memory_generation: 0,
            native_detail: None,
            launch_profile: None,
            launch_query: None,
            launch_note: None,
            launch_hibernation: false,
            profile_changes: BTreeMap::new(),
            error: None,
            load_state: ConfigLoad::Idle,
            testing_notification: false,
            notification_result: None,
            page: Page::Profiles,
            settled: settled::History::default(),
            projects,
            remote,
            settled_search,
            settled_query: String::new(),
            scrolls,
            pending_scroll: None,
            search,
            query: String::new(),
            collapsed: Page::ALL
                .into_iter()
                .filter(|page| *page != Page::Profiles)
                .collect(),
            nav_selection: (Page::Profiles, None),
            anchors,
            row_anchors: BTreeMap::new(),
            focus,
        };
        cx.defer_in(window, |view, window, cx| {
            view.rebuild_project_picker(window, cx);
            if view.load_generation == 0 {
                view.load(window, cx);
            }
        });
        settings
    }

    fn busy(&self) -> bool {
        self.baseline.is_none()
            || self.recovery_busy
            || self
                .draft
                .layers
                .as_ref()
                .is_some_and(|layers| !layers.errors.is_empty())
    }

    fn open_projects(&self, cx: &App) -> Vec<crate::workbench::ProjectContext> {
        let workbench = cx.global::<crate::workbench::Workbench>();
        if workbench.projects.is_empty()
            && !workbench.projects_ready
            && !self.project_name.is_empty()
        {
            vec![crate::workbench::ProjectContext {
                name: self.project_name.clone(),
                endpoint: self.endpoint.clone(),
                connection: workbench.connection,
            }]
        } else {
            workbench.projects.clone()
        }
    }

    fn rebuild_project_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options: Vec<_> = self
            .open_projects(cx)
            .into_iter()
            .map(|project| (project.endpoint.url(), project.name))
            .collect();
        let selected = if self.app_scope {
            String::new()
        } else {
            self.endpoint.url()
        };
        if options == self.project_picker_options && selected == self.project_picker_endpoint {
            return;
        }
        let focus = self.project_picker.focus_handle(cx);
        let picker = cx.new(|cx| {
            let entries = options
                .iter()
                .map(|(value, label)| SelectItem::new(value.clone(), label.clone()))
                .collect();
            crate::picker::ScopeState::new(entries, selected.clone(), window, cx).with_focus(focus)
        });
        cx.observe(&picker, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&picker, window, |view, _, event, window, cx| {
            if let SelectEvent::Changed(values) = event
                && let Some(selected) = values.first()
                && let Some(project) = view
                    .open_projects(cx)
                    .into_iter()
                    .find(|project| project.endpoint.url() == *selected)
            {
                view.switch_scope(false, window, cx);
                if project.endpoint != view.endpoint {
                    view.switch_project(Some(project), Box::new(|_| {}), window, cx);
                }
            }
        })
        .detach();
        self.project_picker = picker;
        self.project_picker_options = options;
        self.project_picker_endpoint = selected;
    }

    fn switch_scope(&mut self, app_scope: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_scope == app_scope || (!app_scope && !self.project_available) {
            return;
        }
        self.app_scope = app_scope;
        self.memory_editor = None;
        self.row_errors.remove("config-file");
        self.row_notes.clear();
        self.editor = None;
        self.native_detail = None;
        if !self.page.visible_in(app_scope) {
            self.select_page(Page::Profiles, cx);
            self.nav_selection = (self.page, None);
        }
        self.sync_scope(window, cx);
        self.rebuild_project_picker(window, cx);
        cx.notify();
    }

    pub(crate) fn open_for_project(
        &mut self,
        project: crate::workbench::ProjectContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::permissions::refresh(&project.endpoint, cx);
        if self.endpoint != project.endpoint {
            self.app_scope = false;
            self.switch_project(Some(project), Box::new(|_| {}), window, cx);
        } else {
            self.switch_scope(false, window, cx);
            if self.page == Page::Memory {
                self.memory_endpoint = None;
                self.load_memory(cx);
            }
        }
    }

    fn sync_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let global = self.page.config_global(self.app_scope);
        if self.baseline.is_some()
            && self.draft.global != global
            && let Some(config) = self.writer.desired_scoped(&self.endpoint, global)
        {
            self.baseline = Some(config.clone());
            self.install(config, window, cx);
        }
    }

    fn config_path(&self) -> Result<PathBuf, String> {
        if let Some(layers) = &self.draft.layers {
            return Ok(if self.app_scope {
                layers.global_path.clone()
            } else {
                layers.project_path.clone()
            });
        }
        if self.app_scope {
            if let Some(home) = std::env::var_os("TREADLE_HOME") {
                return Ok(PathBuf::from(home).join("config.json"));
            }
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        settings_config_path(
            self.app_scope,
            self.project_root.as_deref(),
            home.as_deref(),
        )
    }

    fn commit(&mut self, row: &str, cx: &mut Context<Self>) {
        if self.baseline.is_some() {
            if let Some(note) = self.draft.repair_review(&self.native) {
                self.row_notes.insert("review-profile".into(), note);
                self.rebuild_reviewer(cx);
            }
            self.row_errors.remove(row);
            self.writer
                .enqueue(&self.endpoint, row, &self.presented, &self.draft);
            self.presented = self.draft.clone();
        }
        cx.notify();
    }

    fn commit_number(&mut self, row: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = match row {
            "max-workers" => &self.workers,
            "checks-max-parallel" => &self.check_slots,
            "review-auto-fix-rounds" => &self.review_fix_rounds,
            "Mark stuck after" => &self.stuck,
            "worktree-setup-timeout" => &self.setup_timeout,
            "archive-limit" => &self.archive_limit,
            _ => &self.hibernate,
        };
        let (value, note) = number::commit(&input.read(cx).value(), number::spec(row));
        input.update(cx, |input, cx| {
            input.set_value(value.to_string(), window, cx)
        });
        if let Some(note) = note {
            self.row_notes.insert(row.into(), note);
        }
        let result = match row {
            "archive-limit" => {
                self.draft.archive.limit_mb = value as u32;
                Ok(())
            }
            "checks-max-parallel" => {
                self.draft.checks.max_parallel = value as usize;
                Ok(())
            }
            "review-auto-fix-rounds" => {
                self.draft.review.auto_fix_rounds = value as u8;
                Ok(())
            }
            "max-workers" => parse_max_workers(self.workers.read(cx).value().as_str())
                .map(|value| self.draft.max_workers = value),
            "Mark stuck after" => parse_timer(self.stuck.read(cx).value().as_str())
                .map(|value| self.draft.stuck_after_min = value),
            "worktree-setup-timeout" => {
                parse_setup_timeout(self.setup_timeout.read(cx).value().as_str())
                    .map(|value| self.draft.worktree_setup_timeout = value)
            }
            _ => parse_timer(self.hibernate.read(cx).value().as_str())
                .map(|value| self.draft.hibernate_after_min = value),
        };
        match result {
            Ok(()) => self.commit(row, cx),
            Err(error) => {
                self.row_errors.insert(row.into(), error.into());
                cx.notify();
            }
        }
    }

    fn row_error(&self, row: &str) -> Option<String> {
        self.row_errors.get(row).cloned().or_else(|| {
            self.writer
                .error_scoped(&self.endpoint, self.draft.global, row)
        })
    }

    fn edit_config(&mut self, cx: &mut Context<Self>) {
        self.row_errors.remove("config-file");
        cx.notify();
        let path = match self.config_path() {
            Ok(path) => path,
            Err(error) => {
                self.row_errors.insert("config-file".into(), error);
                cx.notify();
                return;
            }
        };
        let app_scope = self.app_scope;
        let result = background(move || {
            if app_scope {
                prepare_app_config(&path)?;
            }
            crate::file_viewer::path_actions::open_editor(&path)
        });
        let generation = self.load_generation;
        cx.spawn(async move |view, cx| {
            if let Ok(Err(error)) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.load_generation == generation && view.app_scope == app_scope {
                        view.row_errors.insert("config-file".into(), error);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn sync_committed(
        &mut self,
        config: Config,
        row: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review_instructions.read(cx).value().trim()
            == self
                .draft
                .review
                .instructions
                .as_deref()
                .unwrap_or_default()
            && self
                .writer
                .error_scoped(&self.endpoint, self.draft.global, "review-instructions")
                .is_none()
        {
            self.review_instructions.update(cx, |input, cx| {
                input.set_value(
                    config.local_review_instructions().unwrap_or_default(),
                    window,
                    cx,
                )
            });
        }
        for (input, before, after) in [
            (
                &self.review_fix_rounds,
                self.draft.review.auto_fix_rounds.to_string(),
                config.review.auto_fix_rounds.to_string(),
            ),
            (
                &self.workers,
                self.draft.max_workers.to_string(),
                config.max_workers.to_string(),
            ),
            (
                &self.stuck,
                self.draft.stuck_after_min.to_string(),
                config.stuck_after_min.to_string(),
            ),
            (
                &self.hibernate,
                self.draft.hibernate_after_min.to_string(),
                config.hibernate_after_min.to_string(),
            ),
            (
                &self.setup_timeout,
                self.draft.worktree_setup_timeout.to_string(),
                config.worktree_setup_timeout.to_string(),
            ),
            (
                &self.archive_limit,
                self.draft.archive.limit_mb.to_string(),
                config.archive.limit_mb.to_string(),
            ),
        ] {
            if input.read(cx).value().trim().parse::<u128>().ok() == before.parse::<u128>().ok()
                && before != after
            {
                input.update(cx, |input, cx| input.set_value(after, window, cx));
            }
        }
        if self.setup_command.read(cx).value().as_str()
            == self.draft.worktree_setup.as_deref().unwrap_or_default()
            && self.draft.worktree_setup != config.worktree_setup
        {
            self.setup_command.update(cx, |input, cx| {
                input.set_value(
                    config.worktree_setup.clone().unwrap_or_default(),
                    window,
                    cx,
                )
            });
        }
        if self.run_command.read(cx).value().as_str()
            == self.draft.workspaces.run.as_deref().unwrap_or_default()
            && self.draft.workspaces.run != config.workspaces.run
        {
            self.run_command.update(cx, |input, cx| {
                input.set_value(
                    config.workspaces.run.clone().unwrap_or_default(),
                    window,
                    cx,
                )
            });
        }
        if self.collision_ignore.read(cx).value().as_str()
            == self.draft.collisions.ignore.join("\n")
            && self.draft.collisions.ignore != config.collisions.ignore
            && self
                .writer
                .error_scoped(&self.endpoint, self.draft.global, "collisions-ignore")
                .is_none()
        {
            self.collision_ignore.update(cx, |input, cx| {
                input.set_value(config.collisions.ignore.join("\n"), window, cx)
            });
        }
        if let Some((old, name, field)) = self.profile_changes.get(row).cloned()
            && let Some(editor) = self.editor.clone()
        {
            let error = self
                .writer
                .error_scoped(&self.endpoint, self.draft.global, row);
            let profile = config
                .profiles
                .get(&name)
                .or_else(|| old.as_ref().and_then(|old| config.profiles.get(old)))
                .cloned();
            editor.update(cx, |editor, cx| {
                if editor.old.as_ref() != Some(&name) {
                    return;
                }
                if let Some(error) = error {
                    editor.write_errors.insert(field.into(), error);
                    let restored_name = if config.profiles.contains_key(&name) {
                        Some(name.clone())
                    } else {
                        old
                    };
                    editor.old = restored_name.clone();
                    editor.sync_field(
                        profile.unwrap_or(Profile {
                            agent: "claude".into(),
                            approval: ask(),
                            ..Default::default()
                        }),
                        restored_name,
                        field,
                        window,
                        cx,
                    );
                } else {
                    editor.write_errors.remove(field);
                    if row.starts_with("profile-reset:")
                        && let Some(profile) = profile
                    {
                        editor.sync_field(profile, Some(name.clone()), field, window, cx);
                    }
                }
                cx.notify();
            });
        }
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| {
                editor.set_scope(&config);
                cx.notify();
            });
        }
        self.presented = config.clone();
        self.sync_terminal(&config, window, cx);
        let merge_changed = self.draft.merge != config.merge;
        self.draft = config;
        self.collision_mode.update(cx, |state, cx| {
            state.set_selected([self.draft.collisions.mode.value().to_owned()], cx)
        });
        self.human_review.update(cx, |state, cx| {
            state.set_selected([self.draft.review.human.clone()], cx)
        });
        if merge_changed {
            self.rebuild_merge(window, cx);
        }
        if row == "hibernate-mode" {
            self.rebuild_hibernate(cx);
        }
        if row.starts_with("review") || row.starts_with("profile") {
            self.rebuild_reviewer(cx);
        }
    }

    fn connected(&self, cx: &App) -> bool {
        let workbench = cx.global::<crate::workbench::Workbench>();
        workbench
            .projects
            .iter()
            .find(|project| project.endpoint == self.endpoint)
            .map(|project| project.connection == crate::workbench::Connection::Connected)
            .unwrap_or(
                workbench.endpoint == self.endpoint
                    && workbench.connection == crate::workbench::Connection::Connected,
            )
    }

    fn next_load_generation(&mut self, reason: &str, cx: &mut Context<Self>) {
        if self.load_state.busy() {
            self.finish_load(Some("Settings load superseded."), cx);
        }
        let next = self.load_generation.wrapping_add(1);
        loading::debug(
            self.load_generation,
            "generation-change",
            serde_json::json!({"next": next, "reason": reason}),
        );
        self.load_generation = next;
    }

    fn finish_load(&mut self, failure: Option<&str>, cx: &mut Context<Self>) {
        let unfinished = std::mem::take(&mut self.load_pending);
        if let Some(error) = failure {
            for part in &unfinished {
                self.load_errors.insert(*part, error.into());
            }
        }
        self.error = if self.load_errors.is_empty() {
            failure.map(str::to_owned)
        } else {
            Some(
                self.load_errors
                    .values()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        };
        self.load_state
            .finish(self.error.is_none(), self.connected(cx));
        loading::debug(
            self.load_generation,
            "finish",
            serde_json::json!({
                "outcome": if self.error.is_none() { "loaded" } else { "failed" },
                "pending": self.load_pending.len(),
                "unfinished": unfinished,
                "elapsed_ms": self.load_started.take().map(|started| started.elapsed().as_millis()),
                "error": self.error,
                "reason": failure,
            }),
        );
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.next_load_generation("load", cx);
        let generation = self.load_generation;
        self.load_started = Some(Instant::now());
        self.error = None;
        self.load_state.start();
        self.load_skills(None, cx);
        let parts = if self.load_errors.is_empty() {
            Part::ALL.to_vec()
        } else {
            self.load_errors.keys().copied().collect()
        };
        let mut pending = parts.len();
        self.load_pending = parts.iter().copied().collect();
        loading::debug(
            generation,
            "start",
            serde_json::json!({"endpoint": self.endpoint.url(), "parts": parts, "pending": pending}),
        );
        if pending == 0 {
            self.finish_load(None, cx);
            return;
        }
        let updates = loading::start(self.endpoint.clone(), parts, generation);
        cx.spawn_in(window, async move |view, cx| {
            loading::debug(generation, "receiver-start", serde_json::json!({"pending": pending}));
            while pending > 0 {
                let update = updates.recv().await;
                pending -= 1;
                // The entity's inferred window can be absent before its first paint.
                let active = cx.update(|window, cx| view.update(cx, |view, cx| {
                    if view.load_generation != generation {
                        loading::debug(generation, "superseded", serde_json::json!({"current": view.load_generation, "pending": pending}));
                        return false;
                    }
                    loading::debug(generation, "part-applied", serde_json::json!({"part": update.as_ref().ok().map(|(part, _)| format!("{part:?}")), "pending": pending}));
                    match update {
                        Ok((part, result)) => {
                            view.apply_load_result(part, result, window, cx);
                        }
                        Err(_) => {
                            view.finish_load(Some("Couldn't load settings. Try again."), cx);
                            return false;
                        }
                    }
                    view.error = (!view.load_errors.is_empty()).then(|| {
                        view.load_errors
                            .values()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("; ")
                    });
                    if view.load_pending.is_empty() {
                        view.finish_load(None, cx);
                    }
                    cx.notify();
                    true
                })).and_then(std::convert::identity);
                if let Err(error) = &active {
                    loading::debug(generation, "update-failed", serde_json::json!({"error": error.to_string(), "pending": pending}));
                    let _ = view.update(cx, |view, cx| {
                        if view.load_generation == generation {
                            view.finish_load(Some("Settings window unavailable. Try again."), cx);
                        }
                    });
                }
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn apply_load_result(
        &mut self,
        part: Part,
        result: Result<Loaded, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_pending.remove(&part);
        match result {
            Ok(loaded) => {
                self.load_errors.remove(&part);
                match loaded {
                    Loaded::Project(repo, agents, storage) => {
                        self.agents = agents;
                        self.storage = storage;
                        if let Some(editor) = &self.editor {
                            editor.update(cx, |editor, cx| {
                                editor.set_agents(&self.agents, window, cx)
                            });
                        }
                        self.project_available =
                            !cx.global::<crate::workbench::Workbench>().projects_ready
                                || !self.open_projects(cx).is_empty();
                        if self.project_name.is_empty() {
                            self.project_name = repo
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "Project".into());
                        }
                        self.project_root = Some(repo);
                        self.rebuild_project_picker(window, cx);
                    }
                    Loaded::Config(config) => {
                        self.watch_config(&config, window, cx);
                        self.writer.seed(&self.endpoint, config.global_config());
                        self.baseline = Some(config.clone());
                        self.writer.seed(&self.endpoint, config.clone());
                        self.install(
                            self.writer
                                .desired_scoped(
                                    &self.endpoint,
                                    self.page.config_global(self.app_scope),
                                )
                                .unwrap_or(config),
                            window,
                            cx,
                        );
                        if let Some((page, offset)) = self.pending_scroll.take()
                            && self.page == page
                        {
                            self.scrolls[&page].set_offset(offset);
                        }
                    }
                    Loaded::Profiles(profiles) => {
                        self.native = profiles.into_iter().filter(|p| !p.editable()).collect();
                        self.rebuild_reviewer(cx);
                    }
                    Loaded::Models(models) => {
                        self.models = models;
                        self.models_error = None;
                    }
                }
            }
            Err(error) => {
                if part == Part::Models {
                    self.models_error = Some(format!("{error}. Enter a model ID."));
                }
                self.load_errors.insert(part, error);
            }
        }
        if !self.query.trim().is_empty() {
            self.search_changed(window, cx);
        }
    }

    fn install(&mut self, config: Config, window: &mut Window, cx: &mut Context<Self>) {
        self.presented = config.clone();
        self.review_instructions.update(cx, |input, cx| {
            input.set_value(
                config.local_review_instructions().unwrap_or_default(),
                window,
                cx,
            )
        });
        self.review_fix_rounds.update(cx, |input, cx| {
            input.set_value(config.review.auto_fix_rounds.to_string(), window, cx)
        });
        self.workers.update(cx, |input, cx| {
            input.set_value(config.max_workers.to_string(), window, cx)
        });
        self.stuck.update(cx, |input, cx| {
            input.set_value(config.stuck_after_min.to_string(), window, cx)
        });
        self.hibernate.update(cx, |input, cx| {
            input.set_value(config.hibernate_after_min.to_string(), window, cx)
        });
        self.setup_command.update(cx, |input, cx| {
            input.set_value(
                config.worktree_setup.clone().unwrap_or_default(),
                window,
                cx,
            )
        });
        self.setup_timeout.update(cx, |input, cx| {
            input.set_value(config.worktree_setup_timeout.to_string(), window, cx)
        });
        self.archive_limit.update(cx, |input, cx| {
            input.set_value(config.archive.limit_mb.to_string(), window, cx)
        });
        self.run_command.update(cx, |input, cx| {
            input.set_value(
                config.workspaces.run.clone().unwrap_or_default(),
                window,
                cx,
            )
        });
        self.draft = config;
        self.rebuild_merge(window, cx);
        self.collision_ignore.update(cx, |input, cx| {
            input.set_value(self.draft.collisions.ignore.join("\n"), window, cx)
        });
        self.collision_mode.update(cx, |state, cx| {
            state.set_selected([self.draft.collisions.mode.value().to_owned()], cx)
        });
        self.human_review.update(cx, |state, cx| {
            state.set_selected([self.draft.review.human.clone()], cx)
        });
        self.rebuild_terminal(window, cx);
        self.folder_error = None;
        self.rebuild_hibernate(cx);
        self.editor = None;
        self.native_detail = None;
        self.error = None;
        self.profile_errors.clear();
        self.rebuild_reviewer(cx);
    }

    fn profiles(&self) -> Vec<NativeProfile> {
        self.draft.profile_catalog(&self.native)
    }

    pub fn switch_project(
        &mut self,
        project: Option<crate::workbench::ProjectContext>,
        done: Box<dyn FnOnce(&mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_switch = Some(PendingSwitch { project, done });
        self.finish_switch(window, cx);
    }

    fn finish_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_switch.take() else {
            return;
        };
        if self.page != Page::Settled {
            self.pending_scroll = Some((self.page, self.scrolls[&self.page].offset()));
        }
        self.next_load_generation("project-switch", cx);
        self.memory_editor = None;
        self.settled.reset();
        self.settled_query.clear();
        self.settled_search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.scrolls[&Page::Settled].set_offset(point(px(0.), px(0.)));
        self.load_errors.clear();
        self.baseline = None;
        self.project_root = None;
        self.storage = Default::default();
        self.folder_error = None;
        self.editor = None;
        self.native_detail = None;
        self.native.clear();
        self.models = Models::default();
        self.models_error = None;
        self.profile_errors.clear();
        self.row_errors.clear();
        if let Some(project) = pending.project {
            self.project_available = true;
            self.endpoint = project.endpoint;
            self.project_name = project.name;
            if !self.page.visible_in(self.app_scope) {
                self.select_page(Page::Profiles, cx);
                self.nav_selection = (self.page, None);
                self.pending_scroll = None;
            }
            self.load(window, cx);
            if self.page == Page::Memory {
                self.load_memory(cx);
            }
            if self.page == Page::Settled {
                self.load_settled(cx);
            }
        } else {
            self.project_available = false;
            self.app_scope = true;
            if !self.page.visible_in(true) {
                self.select_page(Page::Profiles, cx);
                self.nav_selection = (self.page, None);
            }
            self.project_name = "No project".into();
            self.skills_busy = false;
            self.load_state = ConfigLoad::Idle;
            self.error = Some("Open a project to edit its settings.".into());
        }
        self.rebuild_project_picker(window, cx);
        (pending.done)(cx);
        cx.notify();
    }

    pub fn cancel_switch_to(&mut self, endpoint: &Endpoint, cx: &mut Context<Self>) {
        if self
            .pending_switch
            .as_ref()
            .and_then(|pending| pending.project.as_ref())
            .is_some_and(|project| &project.endpoint == endpoint)
        {
            self.pending_switch = None;
            cx.notify();
        }
    }
}

pub fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> gpui_kit::base::async_util::Receiver<Result<T, String>> {
    let (sender, receiver) = gpui_kit::base::async_util::unbounded();
    std::thread::spawn(move || {
        let _ = sender.try_send(work());
    });
    receiver
}

fn settings_config_path(
    app_scope: bool,
    project: Option<&Path>,
    home: Option<&Path>,
) -> Result<PathBuf, String> {
    if app_scope {
        home.map(|home| home.join(".treadle/config.json"))
            .ok_or_else(|| "Home folder unavailable".into())
    } else {
        project
            .map(|project| project.join(".treadle/config.json"))
            .ok_or_else(|| "Project folder unavailable".into())
    }
}

fn prepare_app_config(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().ok_or("App config folder unavailable")?)
        .map_err(|error| error.to_string())?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            std::io::Write::write_all(&mut file, b"{}\n").map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn config_escape_hatch_uses_the_selected_scope_and_preserves_app_data() {
        let project = std::path::Path::new("/fixture/project");
        let home = std::path::Path::new("/fixture/home");
        assert_eq!(
            super::settings_config_path(false, Some(project), Some(home)).unwrap(),
            project.join(".treadle/config.json")
        );
        assert_eq!(
            super::settings_config_path(true, Some(project), Some(home)).unwrap(),
            home.join(".treadle/config.json")
        );
        assert!(super::settings_config_path(true, Some(project), None).is_err());
        let dir = std::env::temp_dir().join(format!(
            "t53-app-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("Treadle/config.json");
        super::prepare_app_config(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        std::fs::write(&path, "{\"future\":true}\n").unwrap();
        super::prepare_app_config(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"future\":true}\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_load_starts_before_connection_notifications_and_keeps_the_loaded_draft() {
        let mut load = super::ConfigLoad::default();
        load.start();
        assert!(load.busy());
        assert!(!load.reconnect(false));
        assert!(
            !load.reconnect(true),
            "a connected poll must not duplicate the request"
        );
        load.finish(true, false);
        assert!(!load.busy());
        assert!(
            !load.reconnect(true),
            "later polls must preserve the loaded draft"
        );
    }

    #[test]
    fn failed_config_load_can_retry_and_recovers_when_a_lost_connection_returns() {
        let mut load = super::ConfigLoad::default();
        load.start();
        load.finish(false, true);
        assert!(!load.busy());
        assert!(
            !load.reconnect(true),
            "an API error waits for explicit Retry"
        );
        load.start();
        assert!(load.busy(), "Retry starts a fresh request");
        load.finish(false, false);
        assert!(!load.busy());
        assert!(!load.reconnect(false));
        assert!(load.reconnect(true));
        load.start();
        load.finish(true, true);
        assert_eq!(load, super::ConfigLoad::Idle);
    }
}
