use super::*;

mod delivery;
mod fixture;
mod memory;
pub(super) mod merge;
pub(super) mod monitor;
mod notifications;
mod permissions;
pub(super) mod profiles;
pub(super) mod projects;
pub(super) mod remote;
mod render;
mod review;
mod safety;
pub(super) mod skills;
pub(super) mod workspaces;

use crate::picker::scope_button;
use gpui_cn::{Icon, TitleBar};
use gpui_kit::{assets::IconName, base::Button as NavButton};

const NAV_WIDTH: f32 = SETTINGS_NAV_WIDTH;
pub(super) use profiles::{DESCRIPTION_HELP, NATIVE_EMPTY, TREADLE_EMPTY};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Page {
    Skills,
    Terminal,
    Profiles,
    Memory,
    Review,
    Merge,
    Monitor,
    Workspaces,
    Settled,
    Safety,
    Notifications,
    Delivery,
    Permissions,
    Projects,
    Remote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageKind {
    Overridable,
    AppOnly,
    ProjectOnly,
}

const PAGE_GROUPS: [(&str, &[Page]); 3] = [
    (
        "GENERAL",
        &[
            Page::Projects,
            Page::Remote,
            Page::Notifications,
            Page::Delivery,
            Page::Terminal,
            Page::Permissions,
            Page::Skills,
        ],
    ),
    (
        "AGENTS",
        &[
            Page::Profiles,
            Page::Memory,
            Page::Review,
            Page::Monitor,
            Page::Safety,
        ],
    ),
    (
        "WORKSPACES",
        &[Page::Workspaces, Page::Merge, Page::Settled],
    ),
];

impl Page {
    pub(super) fn sections(self) -> &'static [&'static str] {
        match self {
            Self::Profiles => &["TREADLE", "NATIVE"],
            Self::Memory => &["NOTES", "STORAGE"],
            Self::Terminal => &["COLORS", "FONT", "AGENT ENVIRONMENT", "BEHAVIOR"],
            Self::Review => &["WORKFLOW"],
            Self::Merge => &["WORKFLOW", "CHECK COMMANDS", "TIMEOUTS"],
            Self::Skills => &["INSTALLATION"],
            Self::Monitor => &["AGENTS", "HIBERNATION", "ACTIVITY"],
            Self::Workspaces => &["REQUESTS", "COLLISIONS", "STORAGE", "SETUP"],
            Self::Settled => &[],
            Self::Remote => &[
                "ACCESS",
                "CONNECTION",
                "PAIR IPHONE",
                "DEVICES",
                "RECENT ACTIONS",
            ],
            Self::Safety => &["APPROVAL POLICY"],
            Self::Notifications => &["TASK EVENTS"],
            Self::Delivery => &["DESKTOP"],
            Self::Permissions => &["COMPUTER USE"],
            Self::Projects => &[
                "MACHINE SERVER",
                "OPEN PROJECTS",
                "GLOBAL CONFIG",
                "WHEN TREADLE QUITS",
            ],
        }
    }
    pub const ALL: [Self; 15] = [
        Self::Projects,
        Self::Remote,
        Self::Notifications,
        Self::Delivery,
        Self::Terminal,
        Self::Permissions,
        Self::Skills,
        Self::Profiles,
        Self::Memory,
        Self::Review,
        Self::Monitor,
        Self::Safety,
        Self::Workspaces,
        Self::Merge,
        Self::Settled,
    ];
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Profiles => "Profiles",
            Self::Memory => "Memory",
            Self::Terminal => "Terminal",
            Self::Skills => "Agent skills",
            Self::Review => "Review",
            Self::Merge => "Merge",
            Self::Monitor => "Monitor",
            Self::Workspaces => "Workspaces",
            Self::Settled => "Settled tasks",
            Self::Safety => "Safety",
            Self::Notifications => "Notifications",
            Self::Delivery => "Delivery",
            Self::Permissions => "Permissions",
            Self::Projects => "Projects",
            Self::Remote => "Remote access",
        }
    }
    fn icon(self) -> IconName {
        match self {
            Self::Profiles => IconName::Terminal,
            Self::Memory => IconName::BookOpen,
            Self::Terminal => IconName::Terminal,
            Self::Skills => IconName::BookOpen,
            Self::Review => IconName::Check,
            Self::Merge => IconName::GitMerge,
            Self::Monitor => IconName::Activity,
            Self::Workspaces => IconName::Folder,
            Self::Settled => IconName::Archive,
            Self::Safety => IconName::Shield,
            Self::Notifications => IconName::Bell,
            Self::Delivery => IconName::Bell,
            Self::Permissions => IconName::Eye,
            Self::Projects => IconName::Folder,
            Self::Remote => IconName::Link,
        }
    }
    pub(super) fn visible_in(self, app_scope: bool) -> bool {
        match self.kind() {
            PageKind::AppOnly => app_scope,
            PageKind::ProjectOnly => !app_scope,
            PageKind::Overridable => true,
        }
    }
    pub(super) fn app_wide(self) -> bool {
        self.kind() == PageKind::AppOnly
    }
    pub(super) fn kind(self) -> PageKind {
        match self {
            Self::Profiles
            | Self::Memory
            | Self::Review
            | Self::Merge
            | Self::Monitor
            | Self::Safety
            | Self::Workspaces
            | Self::Notifications => PageKind::Overridable,
            Self::Permissions
            | Self::Skills
            | Self::Delivery
            | Self::Terminal
            | Self::Projects
            | Self::Remote => PageKind::AppOnly,
            Self::Settled => PageKind::ProjectOnly,
        }
    }
    pub(super) fn config_global(self, app_scope: bool) -> bool {
        self.app_wide() || app_scope
    }
}

fn page_header(page: Page) -> Div {
    div()
        .flex_none()
        .min_w_0()
        .px(px(SETTINGS_CONTENT_PADDING))
        .pt(px(SETTINGS_PAGE_TITLE_GAP))
        .pb(px(SETTINGS_TITLE_SECTION_GAP))
        .flex()
        .flex_col()
        .gap(px(SPACE_1))
        .child(
            page_title(page.label())
                .line_height(px(SETTINGS_TITLE_LINE_HEIGHT))
                .id("settings-page-title")
                .role(AccessibleRole::Heading)
                .aria_level(1)
                .aria_label(page.label()),
        )
}

pub(super) fn page_status() -> Div {
    div()
        .min_w_0()
        .px(px(SETTINGS_CONTENT_PADDING))
        .pb(px(SPACE_2))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(SPACE_2))
}

fn navigation_entries(collapsed: &BTreeSet<Page>) -> Vec<(Page, Option<&'static str>)> {
    Page::ALL
        .into_iter()
        .flat_map(|page| {
            std::iter::once((page, None)).chain(
                page.sections()
                    .iter()
                    .filter(move |_| !collapsed.contains(&page))
                    .map(move |&section| (page, Some(section))),
            )
        })
        .collect()
}

fn scope_segment() -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(SETTINGS_SCOPE_SEGMENT_HEIGHT))
}

impl Settings {
    /// The ⚠s after the page title: Settings that failed to load, settled
    /// tasks that failed to load, and a failed config.json action.
    fn page_error_marks(&self, cx: &mut Context<Self>) -> Vec<crate::ui::kit::ErrorMark> {
        let mut marks = Vec::new();
        if let Some(error) = self.error.clone().filter(|_| !self.page.app_wide()) {
            let mark = error_mark("settings-load-error", error);
            marks.push(if matches!(self.load_state, ConfigLoad::Failed { .. }) {
                mark.retry(
                    "retry-settings",
                    "Retry loading Settings",
                    cx.listener(|view, _, window, cx| view.load(window, cx)),
                )
            } else {
                mark
            });
        }
        if self.page == Page::Settled
            && let Some(error) = self.settled.error.clone()
        {
            marks.push(error_mark("settled-error", error).retry(
                "retry-settled",
                "Retry loading settled tasks",
                cx.listener(|view, _, _, cx| {
                    if !view.settled.loading {
                        view.load_settled(cx)
                    }
                }),
            ));
        }
        if let Some(error) = self.row_error("config-file") {
            marks.push(error_mark("config-file-error", error));
        }
        marks
    }

    fn settings_header(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let profile_name = self
            .editor
            .as_ref()
            .map(|editor| {
                editor
                    .read(cx)
                    .old
                    .clone()
                    .unwrap_or_else(|| "New profile".into())
            })
            .or_else(|| self.native_detail.as_ref().map(profile_display_name));
        let title = if let Some(editor) = &self.memory_editor {
            let name = editor.read(cx).name();
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    Button::new("memory-breadcrumb")
                        .ghost()
                        .label("Memory")
                        .accessibility_label("Back to Memory")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.memory_editor = None;
                            cx.notify();
                        })),
                )
                .child(metadata("›"))
                .child(
                    page_title(name.clone())
                        .min_w_0()
                        .text_ellipsis()
                        .id("settings-page-title")
                        .role(AccessibleRole::Heading)
                        .aria_level(1)
                        .aria_label(format!("Memory › {name}")),
                )
        } else if self.page == Page::Terminal && self.terminal_palette {
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    Button::new("terminal-breadcrumb")
                        .ghost()
                        .label("Terminal")
                        .accessibility_label("Back to Terminal")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.terminal_palette = false;
                            if !view.query.trim().is_empty() {
                                view.search
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                view.query.clear();
                                view.search_changed(window, cx);
                            }
                            cx.notify();
                        })),
                )
                .child(metadata("›"))
                .child(page_title("ANSI colors"))
        } else if let Some(name) = profile_name {
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    Button::new("profiles-breadcrumb")
                        .ghost()
                        .label("Profiles")
                        .accessibility_label("Back to Profiles")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.editor = None;
                            view.native_detail = None;
                            cx.notify();
                        })),
                )
                .child(metadata("›"))
                .child(
                    page_title(name.clone())
                        .line_height(px(SETTINGS_TITLE_LINE_HEIGHT))
                        .id("settings-page-title")
                        .role(AccessibleRole::Heading)
                        .aria_level(1)
                        .aria_label(format!("Profiles › {name}")),
                )
        } else {
            page_header(self.page).p_0()
        };
        let scope = if self.app_scope {
            "All projects"
        } else if self.project_name.is_empty() {
            "Project"
        } else {
            &self.project_name
        };
        div()
            .id("settings-header")
            .flex_none()
            .min_w_0()
            .px(px(SETTINGS_CONTENT_PADDING))
            .pt(px(SETTINGS_HEADER_TOP))
            .pb(px(SETTINGS_TITLE_SECTION_GAP))
            .child(
                metadata(format!("{scope} › {}", self.page.label()))
                    .id("settings-breadcrumb")
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SETTINGS_ROW_CONTROL_GAP))
                    .mt(px(SETTINGS_PAGE_TITLE_GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(title)
                            .children(self.page_error_marks(cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when_some(self.memory_editor.as_ref(), |actions, editor| {
                                actions.child(editor.update(cx, |editor, cx| editor.actions(cx)))
                            })
                            .when(
                                self.page == Page::Profiles
                                    && self.editor.is_none()
                                    && self.native_detail.is_none(),
                                |actions| actions.child(self.add_profile_button(cx)),
                            )
                            .when(
                                self.page != Page::Projects
                                    && self.page != Page::Remote
                                    && self.memory_editor.is_none(),
                                |actions| {
                                    actions
                                        .child(self.config_button().h(px(SETTINGS_HEADER_HEIGHT)))
                                },
                            ),
                    ),
            )
    }

    fn scope_switch(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let projects = self.open_projects(cx);
        div()
            .id("settings-scope")
            .role(AccessibleRole::Group)
            .aria_label("Settings scope")
            .w_full()
            .min_w_0()
            .h(px(ROW))
            .flex()
            .relative()
            .p(px(SETTINGS_SCOPE_PADDING))
            .rounded(px(SETTINGS_SCOPE_RADIUS))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(SETTINGS_SCOPE_RADIUS))
                    .border_1()
                    .border_color(rgb(BORDER)),
            )
            .child(
                scope_segment().child(
                    scope_button(
                        "settings-all-projects",
                        "All projects",
                        self.app_scope,
                        false,
                    )
                    .accessibility_label("All projects settings")
                    .on_click(
                        cx.listener(|view, _, window, cx| view.switch_scope(true, window, cx)),
                    ),
                ),
            )
            .when(!projects.is_empty(), |switch| {
                switch.child(
                    scope_segment()
                        .when(projects.len() == 1, |half| {
                            half.child(
                                scope_button(
                                    "settings-project-name",
                                    &self.project_name,
                                    !self.app_scope,
                                    false,
                                )
                                .accessibility_label(format!("{} settings", self.project_name))
                                .on_click(cx.listener(
                                    |view, _, window, cx| view.switch_scope(false, window, cx),
                                )),
                            )
                        })
                        .when(projects.len() > 1, |half| {
                            half.child(crate::picker::ScopePicker::new(
                                &self.project_picker,
                                &self.project_name,
                                !self.app_scope,
                            ))
                        }),
                )
            })
    }
    fn group_heading(name: &str) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!("settings-group-{name}")))
            .role(AccessibleRole::Heading)
            .aria_level(1)
            .aria_label(name.to_owned())
            .min_w_0()
            .h(px(ROW))
            .px(px(SPACE_2))
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .text_size(px(DETAIL_TEXT))
            .text_color(rgb(MUTED))
            .child(name.to_owned())
    }

    pub(super) fn search_entries(&self) -> Vec<search::Entry> {
        let mut entries = search::rows();
        entries.extend(self.file_settings().iter().map(|(key, title, about)| {
            search::Entry::new(Page::Projects, "GLOBAL CONFIG", "config-file", title, about)
                .with_keywords(key)
        }));
        for skill in &self.skills {
            if let Some(row) = entries
                .iter_mut()
                .find(|row| row.id == format!("{}-skills", skill.agent))
            {
                row.description.push_str(&format!(
                    " {} {}",
                    skill.label(),
                    skill.reason.as_deref().unwrap_or_default()
                ));
            }
        }
        for global in [self.app_scope] {
            let config = self.draft.scoped(global);
            entries.extend(
                config
                    .profile_catalog(&self.native)
                    .into_iter()
                    .map(|profile| {
                        search::Entry::new(
                            Page::Profiles,
                            if profile.editable() {
                                "TREADLE"
                            } else {
                                "NATIVE"
                            },
                            &format!("profile-{}", profile.name),
                            &profile.name,
                            &format!(
                                "Agent {} model {} approval {} description {} args {:?} source {}",
                                profile.agent,
                                profile.model.as_deref().unwrap_or_default(),
                                profile.approval,
                                profile.about,
                                config
                                    .profiles
                                    .get(&profile.name)
                                    .map(|profile| &profile.args),
                                profile.config_location(),
                            ),
                        )
                    }),
            );
        }
        entries.retain(|entry| {
            (entry.page.visible_in(self.app_scope) || entry.page.app_wide())
                && !(self.app_scope && entry.page == Page::Merge && entry.section != "WORKFLOW")
                && !(self.app_scope
                    && entry.page == Page::Workspaces
                    && !matches!(entry.section, "REQUESTS" | "COLLISIONS"))
                && !(self.app_scope && entry.page == Page::Memory && entry.section == "STORAGE")
                && (entry.page.app_wide() || self.project_available)
        });
        entries
    }

    pub(crate) fn row_matches(&self, id: &str) -> bool {
        self.search_entries()
            .iter()
            .any(|row| row.page == self.page && row.id == id && row.score(&self.query).is_some())
    }

    pub(super) fn section_matches(&self, section: &str) -> bool {
        self.page.sections().contains(&section)
            && (self.query.trim().is_empty()
                || self.search_entries().iter().any(|row| {
                    row.page == self.page
                        && row.section == section
                        && row.score(&self.query).is_some()
                }))
    }

    pub(super) fn search_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.memory_editor = None;
        self.terminal_palette = false;
        self.editor = None;
        self.native_detail = None;
        let entries = self.search_entries();
        for row in &entries {
            self.row_anchors
                .entry(format!("{:?}/{}", row.page, row.id))
                .or_insert_with(|| ScrollAnchor::for_handle(self.scrolls[&row.page].clone()));
        }
        if !self.query.trim().is_empty()
            && let Some(best) = entries
                .iter()
                .filter_map(|row| row.score(&self.query).map(|score| (score, row)))
                .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.page.cmp(&a.1.page)))
        {
            self.collapsed.remove(&best.1.page);
            let first = entries
                .iter()
                .find(|row| row.page == best.1.page && row.score(&self.query).is_some())
                .unwrap();
            self.navigate(
                (
                    first.page,
                    (!first.section.is_empty()).then_some(first.section),
                ),
                window,
                cx,
            );
            self.terminal_palette = first.id.starts_with("terminal-ansi-");
            if let Some(anchor) = self
                .row_anchors
                .get(&format!("{:?}/{}", first.page, first.id))
            {
                anchor.scroll_to(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn nav_entries(&self) -> Vec<(Page, Option<&'static str>)> {
        let entries = self.search_entries();
        navigation_entries(&self.collapsed)
            .into_iter()
            .filter(|(page, section)| {
                page.visible_in(self.app_scope)
                    && !(self.app_scope
                        && *page == Page::Merge
                        && section.is_some_and(|section| section != "WORKFLOW"))
                    && !(self.app_scope
                        && *page == Page::Workspaces
                        && section
                            .is_some_and(|section| !matches!(section, "REQUESTS" | "COLLISIONS")))
                    && !(self.app_scope && *page == Page::Memory && *section == Some("STORAGE"))
                    && (page.app_wide() || self.project_available)
                    && (self.query.trim().is_empty()
                        || entries.iter().any(|row| {
                            row.page == *page
                                && section.is_none_or(|section| section == row.section)
                                && row.score(&self.query).is_some()
                        }))
            })
            .collect()
    }

    fn navigate(
        &mut self,
        entry: (Page, Option<&'static str>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.memory_editor = None;
        self.editor = None;
        self.native_detail = None;
        if entry.0.app_wide() && !self.app_scope {
            self.switch_scope(true, window, cx);
        }
        self.nav_selection = entry;
        self.select_page(entry.0, cx);
        if let Some(section) = entry.1 {
            if let Some(anchor) = self.anchors.get(&(entry.0, section)) {
                anchor.scroll_to(window, cx);
            }
        } else {
            self.scrolls[&entry.0].set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    pub(super) fn nav_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_picker.read(cx).is_open()
            || self.project_picker.focus_handle(cx).is_focused(window)
        {
            return;
        }
        let entries = self.nav_entries();
        let index = entries
            .iter()
            .position(|entry| *entry == self.nav_selection)
            .unwrap_or(0);
        match event.keystroke.key.as_str() {
            "up" | "down" if !entries.is_empty() => {
                let next = if event.keystroke.key == "up" {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(entries.len() - 1)
                };
                self.navigate(entries[next], window, cx);
            }
            "left" if !self.search.focus_handle(cx).is_focused(window) => {
                self.collapsed.insert(self.nav_selection.0);
                self.nav_selection.1 = None;
            }
            "right" if !self.search.focus_handle(cx).is_focused(window) => {
                self.select_page(self.nav_selection.0, cx);
            }
            _ => {
                if !self.search.focus_handle(cx).is_focused(window)
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.control
                    && let Some(text) = &event.keystroke.key_char
                    && !text.chars().any(char::is_control)
                {
                    self.search.update(cx, |input, cx| {
                        let value = format!("{}{text}", input.value());
                        input.set_value(value, window, cx);
                        input.focus(window, cx);
                    });
                    self.query = self.search.read(cx).value().to_string();
                    self.search_changed(window, cx);
                } else {
                    return;
                }
            }
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    pub(super) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_picker(window, cx) {
            return;
        }
        if self.memory_editor.is_some() {
            self.memory_editor = None;
            cx.notify();
        } else if self.terminal_palette && self.query.trim().is_empty() {
            self.terminal_palette = false;
            cx.notify();
        } else if self.project_picker.read(cx).is_open() {
            self.project_picker
                .update(cx, |picker, cx| picker.close(window, cx));
        } else if self.page == Page::Settled && !self.settled_query.is_empty() {
            self.settled_search
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.settled_query.clear();
            self.scrolls[&Page::Settled].set_offset(point(px(0.), px(0.)));
            cx.notify();
        } else if !self.search.read(cx).value().is_empty() {
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.query.clear();
            self.search_changed(window, cx);
        } else {
            window.remove_window();
        }
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.project_picker.read(cx).is_open() {
            self.project_picker
                .update(cx, |picker, cx| picker.close(window, cx));
            return true;
        }
        for picker in [&self.reviewer, &self.hibernate_mode]
            .into_iter()
            .chain(self.terminal_selects.values())
        {
            if picker.read(cx).is_open() {
                picker.update(cx, |picker, cx| picker.close(window, cx));
                return true;
            }
        }
        self.editor.as_ref().is_some_and(|editor| {
            editor.update(cx, |editor, cx| {
                for picker in [&editor.agent, &editor.approval, &editor.suggestions] {
                    if picker.read(cx).is_open() {
                        picker.update(cx, |picker, cx| picker.close(window, cx));
                        return true;
                    }
                }
                false
            })
        })
    }

    pub fn select_launch_page(&mut self, name: &str, cx: &mut Context<Self>) {
        let global = name.starts_with("all-projects/") || name == "global-profiles";
        let name = name.strip_prefix("all-projects/").unwrap_or(name);
        if global {
            self.app_scope = true;
        }
        self.launch_profile = name.strip_prefix("profiles/").map(str::to_owned);
        self.launch_query = name.strip_prefix("search/").map(str::to_owned);
        let page = match name {
            "review" => Page::Review,
            "memory" => Page::Memory,
            "merge" => Page::Merge,
            "monitor" => Page::Monitor,
            "workspaces" => Page::Workspaces,
            "settled" => Page::Settled,
            "safety" => Page::Safety,
            "notifications" => Page::Notifications,
            "delivery" => Page::Delivery,
            "permissions" => Page::Permissions,
            "projects" => Page::Projects,
            "remote" | "remote-access" => Page::Remote,
            "skills" => Page::Skills,
            "global-profiles" => Page::Profiles,
            "terminal" | "terminal-palette" => Page::Terminal,
            _ => Page::Profiles,
        };
        self.nav_selection = (page, None);
        self.select_page(page, cx);
        self.terminal_palette = name == "terminal-palette";
    }

    pub(super) fn select_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == Page::Memory && page != Page::Memory {
            self.memory_endpoint = None;
        }
        if page == Page::Memory {
            self.load_memory(cx);
        }
        if page == Page::Permissions {
            crate::permissions::refresh(&self.endpoint, cx);
        }
        match page.kind() {
            PageKind::ProjectOnly => self.app_scope = false,
            PageKind::AppOnly => self.app_scope = true,
            PageKind::Overridable => {}
        }
        if page != Page::Profiles {
            self.launch_profile = None;
        }
        if self.page != page {
            self.memory_editor = None;
            self.terminal_palette = false;
            self.editor = None;
            self.native_detail = None;
        }
        if page == Page::Settled && self.page != page {
            self.load_settled(cx);
        }
        self.page = page;
        self.collapsed = Page::ALL
            .into_iter()
            .filter(|other| *other != page)
            .collect();
        cx.notify();
    }
    fn nav(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let nav = div()
            .id("settings-nav")
            .role(AccessibleRole::Tree)
            .aria_label("Settings pages")
            .tab_group()
            .tab_index(0)
            .capture_key_down(cx.listener(Self::nav_key))
            .w(px(NAV_WIDTH))
            .h_full()
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .px(px(SETTINGS_NAV_PADDING))
            .pt(px(SETTINGS_SEARCH_TOP))
            .pb(px(SPACE_3))
            .flex()
            .flex_col()
            .gap(px(SETTINGS_NAV_SEARCH_GAP))
            .child(
                Input::new(&self.search)
                    .accessibility_label("Search settings")
                    .prefix(Icon::from(IconName::Search).size(px(ICON)))
                    .h(px(ROW))
                    .px(px(SETTINGS_NAV_PADDING))
                    .text_size(px(UI_TEXT))
                    .rounded(px(SETTINGS_CHIP_RADIUS))
                    .cleanable(true),
            )
            .child(self.scope_switch(cx));
        let mut tree = div()
            .id("settings-nav-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let entries = self.nav_entries();
        let mut has_group = false;
        for (name, pages) in PAGE_GROUPS {
            let scoped: Vec<_> = entries
                .iter()
                .copied()
                .filter(|(page, _)| pages.contains(page))
                .collect();
            if scoped.is_empty() {
                continue;
            }
            let mut group = div()
                .id(SharedString::from(format!("settings-pages-{name}")))
                .role(AccessibleRole::Group)
                .aria_label(name.to_owned())
                .when(has_group, |group| group.mt(px(SETTINGS_PAGE_TITLE_GAP)))
                .child(Self::group_heading(name));
            for (page, section) in scoped {
                let selected = self.nav_selection == (page, section);
                let label = section
                    .map(|title| rows::section_label(title))
                    .unwrap_or_else(|| page.label().into());
                let row = NavButton::new(SharedString::from(
                    section
                        .map(|section| format!("nav-{page:?}-{section}"))
                        .unwrap_or_else(|| format!("{page:?}")),
                ))
                .role(AccessibleRole::TreeItem)
                .accessibility_label(label.clone())
                .aria_selected(selected)
                .when(section.is_none() && !page.sections().is_empty(), |button| {
                    button.aria_expanded(!self.collapsed.contains(&page))
                })
                .w_full()
                .h(px(ROW))
                .pl(px(if section.is_some() {
                    SETTINGS_NAV_LABEL_INSET
                } else {
                    SPACE_2
                }))
                .pr(px(SPACE_2))
                .justify_start()
                .gap(px(SPACE_2))
                .rounded(px(ROW_RADIUS))
                .text_size(px(UI_TEXT))
                .text_color(rgb(if section.is_some() {
                    if selected { TEXT } else { MUTED }
                } else if selected {
                    ACCENT
                } else {
                    TEXT
                }))
                .when(selected, |button| button.bg(rgb(SELECTED)))
                .when(!selected, |button| {
                    button.hover(|style| style.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, window, cx| {
                        window.activate_window();
                        view.navigate((page, section), window, cx);
                    }),
                )
                .when(section.is_none() && page.sections().is_empty(), |button| {
                    button
                        .child(div().w(px(CONTROL)).h(px(CONTROL)).flex_none())
                        .child(Icon::from(page.icon()).size(px(ICON)))
                })
                .when(section.is_none() && !page.sections().is_empty(), |button| {
                    button
                        .child(
                            Button::new(SharedString::from(format!("collapse-{page:?}")))
                                .ghost()
                                .h(px(CONTROL))
                                .w(px(CONTROL))
                                .accessibility_label(format!(
                                    "{} {}",
                                    if self.collapsed.contains(&page) {
                                        "Expand"
                                    } else {
                                        "Collapse"
                                    },
                                    page.label()
                                ))
                                .icon(
                                    Icon::from(if self.collapsed.contains(&page) {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size(px(ICON)),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if view.collapsed.contains(&page) {
                                        view.select_page(page, cx);
                                    } else {
                                        view.collapsed.insert(page);
                                    }
                                    view.nav_selection = (page, None);
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                        )
                        .child(Icon::from(page.icon()).size(px(ICON)))
                })
                .child(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    window.activate_window();
                    view.navigate((page, section), window, cx);
                }));
                group = group.child(row);
            }
            tree = tree.child(group);
            has_group = true;
        }
        nav.child(tree)
    }
}

#[cfg(test)]
mod tests;
