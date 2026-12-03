//! Window-wide overview, using the same snapshots as each project's sidebar.

use super::*;
use crate::workspace_status::{Gate, WorkspaceStatus};
#[path = "home/summary.rs"]
pub(in crate::ui) mod summary;
use summary::{Need, Summary};
#[path = "home/visits.rs"]
mod visits;
use visits::{Visit, Visits};
#[path = "home/focused.rs"]
pub(in crate::ui) mod focused;
#[path = "home/local.rs"]
mod local;
#[cfg(test)]
#[path = "home/tests.rs"]
mod tests;

#[derive(Default)]
pub(super) struct Home {
    scope: Option<u64>,
    scroll: PanelScroll,
    visits: Visits,
    baseline: Option<Visit>,
    visit_error: Option<String>,
}

impl Attach {
    pub(super) fn show_home(
        &mut self,
        scope: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        workbench::switch_project(
            None,
            move |cx| {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            let scope =
                                scope.filter(|id| view.projects.iter().any(|e| e.id == *id));
                            if view.selected.is_some() || view.home.scope != scope {
                                view.home.scroll = PanelScroll::default();
                                view.home.baseline = scope
                                    .and_then(|id| view.projects.iter().find(|e| e.id == id))
                                    .and_then(|entry| entry.path.as_ref())
                                    .and_then(|path| view.home.visits.0.get(path))
                                    .cloned();
                            }
                            view.selected = None;
                            view.home.scope = scope;
                            if let Some(id) = scope {
                                view.observe_home_visit(id, window, cx);
                            }
                            for entry in &mut view.projects {
                                entry.select_when_ready = false;
                                entry.view.update(cx, |project, cx| {
                                    project.presented = false;
                                    project.workspace_ui.seen_dwell.reset();
                                    project.refresh(window, cx);
                                    cx.notify();
                                });
                            }
                            view.sessions.update(cx, |sessions, cx| sessions.close(cx));
                            workbench::selected(None, cx);
                            view.focus_empty(window, cx);
                            view.persist(cx);
                            cx.notify();
                        });
                    });
                });
            },
            cx,
        );
    }

    pub(super) fn home_page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scope = self
            .home
            .scope
            .filter(|id| self.projects.iter().any(|e| e.id == *id && !e.is_home()));
        let mut segments = div()
            .id("home-project-control")
            .role(Role::Group)
            .aria_label("Home project scope")
            .min_w_0()
            .flex()
            .flex_wrap()
            .gap(px(SPACE_1))
            .p(px(2.))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(6.))
            .child(
                scope_button("home-all", Some("All projects".into()), scope.is_none(), cx)
                    .on_click(cx.listener(|view, _, window, cx| view.show_home(None, window, cx))),
            );
        for entry in self.projects.iter().filter(|entry| !entry.is_home()) {
            let id = entry.id;
            let name = project_name(entry, cx).map(SharedString::from);
            segments = segments.child(
                scope_button(format!("home-scope-{id}"), name, scope == Some(id), cx).on_click(
                    cx.listener(move |view, _, window, cx| view.show_home(Some(id), window, cx)),
                ),
            );
        }
        let mut content =
            div()
                .track_focus(&self.focus)
                .w_full()
                .min_w_0()
                .p(px(SECTION_SPACE))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(SPACE_3))
                .child(
                    page_title("Home")
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .children(self.home.visit_error.clone().map(|error| {
                            crate::ui::kit::ErrorMark::new("home-visit-error", error)
                        })),
                )
                .child(segments);
        if scope.is_none() {
            content = content.child(self.home_workspace_page(cx));
        }
        if self.projects.iter().all(Entry::is_home) {
            content = content
                .child(note(
                    "No projects open. Choose a folder to see its activity here.",
                ))
                .child(
                    Button::new("home-open-project")
                        .outline()
                        .label("Open project…")
                        .on_click(cx.listener(|view, _, window, cx| view.pick_project(window, cx))),
                );
        }
        let available = f32::from(window.viewport_size().width)
            - if self.empty_projects_open {
                PROJECT_WIDTH
            } else {
                0.
            }
            - SECTION_SPACE * 2.;
        let columns = if scope.is_some() || available < 640. {
            1
        } else if available < 960. {
            2
        } else {
            3
        };
        let width = ((available - SPACE_3 * (columns - 1) as f32) / columns as f32).max(0.);
        let mut cards = div().w_full().min_w_0().flex().flex_wrap().gap(px(SPACE_3));
        let mut needs = Vec::new();
        for entry in self
            .projects
            .iter()
            .filter(|entry| !entry.is_home())
            .filter(|e| scope.is_none_or(|id| e.id == id))
        {
            let project = entry.view.read(cx);
            let visit = self.home.baseline(entry.id, entry.path.as_deref());
            let summary = project
                .state
                .as_ref()
                .map(|state| Summary::new(state, visit.map(|v| &v.facts)));
            if let Some(summary) = &summary {
                needs.extend(
                    summary
                        .needs
                        .iter()
                        .cloned()
                        .map(|need| (entry.id, project_name(entry, cx).unwrap_or_default(), need)),
                );
            }
            let id = entry.id;
            let name = project_name(entry, cx);
            // Before its board, a project attached by address has no name or
            // folder yet: bars stand in rather than "Project" and its socket.
            let path = entry
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .or_else(|| project.state.is_some().then(|| project.endpoint.url()));
            let awaiting = project.awaiting_server();
            let project_failed = project.error.is_some();
            let stale =
                project.connection != workbench::Connection::Connected && project.state.is_some();
            let error = entry.error.as_ref().or(project.error.as_ref()).cloned();
            let mut card = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(SPACE_2))
                .child(
                    match &name {
                        Some(name) => section_heading(name.clone()),
                        None => div().h(px(BODY_LINE_HEIGHT)).flex().items_center().child(
                            crate::ui::skeleton::bar("home-card-name-loading", CARD_NAME_WIDTH, cx),
                        ),
                    }
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(error.clone().map(|error| {
                        crate::ui::kit::ErrorMark::new(
                            SharedString::from(format!("home-card-error-{id}")),
                            error,
                        )
                    })),
                )
                .child(match path.clone() {
                    Some(path) => project_path(entry.id, path).into_any_element(),
                    None => crate::ui::skeleton::bar("home-card-path-loading", CARD_PATH_WIDTH, cx)
                        .into_any_element(),
                });
            if let Some(summary) = summary {
                card = card
                    .child(note(summary.counts()))
                    .child(digest(&summary))
                    .child(note(
                        visit
                            .map(|v| {
                                format!(
                                    "Last viewed {}",
                                    crate::relative_time::relative(
                                        Some(v.at),
                                        crate::workspace_report::now_ms()
                                    )
                                )
                            })
                            .unwrap_or_else(|| "First look at this project.".into()),
                    ));
            } else if !entry.loading && entry.error.is_some() || project_failed {
                card = card.child(note("Activity unavailable. Open the project to reconnect."));
            } else if awaiting {
                card = card.child(crate::ui::skeleton::lines(
                    "home-card-loading",
                    &CARD_LINE_WIDTHS,
                    cx,
                ));
            }
            if error.is_none() && stale {
                card = card.child(note("Reconnecting… Showing the last received activity."));
            }
            if scope.is_some() {
                cards = cards.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p(px(SPACE_3))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .bg(rgb(PANEL))
                        .child(card),
                );
            } else {
                cards = cards.child(
                    TreeButton::new(SharedString::from(format!("home-card-{id}")))
                        .accessibility_label(match (&name, &path) {
                            (Some(name), Some(path)) => format!("Focus {name}, {path}"),
                            (Some(name), None) => format!("Focus {name}"),
                            (None, _) => "Focus project, loading".into(),
                        })
                        .w(px(width))
                        .min_w_0()
                        .h_auto()
                        .p(px(SPACE_3))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .rounded(px(ROW_RADIUS))
                        .bg(rgb(PANEL))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .focus_visible(|s| s.border_color(rgb(ACCENT)))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.show_home(Some(id), window, cx)
                        }))
                        .child(card),
                );
            }
        }
        content = content.child(cards);
        if let Some(id) = scope {
            content = content
                .child(
                    Button::new("home-open-focused-project")
                        .outline()
                        .label("Open project")
                        .on_click(
                            cx.listener(move |view, _, window, cx| view.activate(id, window, cx)),
                        ),
                )
                .child(self.home_workspaces(id, cx));
        }
        content = content.child(self.home_needs(needs, cx));
        scroll_view("home-scroll".into(), &self.home.scroll, content).into_any_element()
    }

    fn home_needs(&self, mut needs: Vec<(u64, String, Need)>, cx: &mut Context<Self>) -> Div {
        needs.sort_by(|a, b| (a.2.since, a.0, &a.2.source).cmp(&(b.2.since, b.0, &b.2.source)));
        let mut list = div()
            .w_full()
            .min_w_0()
            .mt(px(SPACE_3))
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(section_heading("Needs you"));
        if needs.is_empty() {
            return list.child(note("Nothing needs you."));
        }
        for (project, name, need) in needs {
            let workspace = need.workspace.clone();
            let source = need.source.clone();
            list = list.child(
                summary::need_row(format!("home-need-{project}-{source}"), Some(&name), &need)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.open_home_workspace(
                            project,
                            workspace.clone(),
                            source.clone(),
                            false,
                            window,
                            cx,
                        )
                    })),
            );
        }
        list
    }

    fn open_home_workspace(
        &mut self,
        id: u64,
        workspace: String,
        source: String,
        report: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let context = self.context(id, cx);
        let owner = cx.weak_entity();
        let handle = window.window_handle();
        workbench::switch_project(
            context,
            move |cx| {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            view.commit_selection(id, window, cx);
                            if let Some(project) = view.active() {
                                project.update(cx, |project, cx| {
                                    if report {
                                        project.open_workspace_report(&workspace, window, cx);
                                    } else {
                                        project.open_workspace_for_need(&source, window, cx);
                                    }
                                });
                            }
                        });
                    });
                });
            },
            cx,
        );
        let _ = window;
    }
}

/// The project's name once known; see `Project::known_name`.
fn project_name(entry: &Entry, cx: &App) -> Option<String> {
    entry.view.read(cx).known_name()
}

/// Bars for a card whose project has no name or board yet.
const CARD_NAME_WIDTH: f32 = 96.;
const CARD_PATH_WIDTH: f32 = 200.;
const CARD_LINE_WIDTHS: [f32; 2] = [140., 220.];

/// A scope tab; a bar stands in for a project name that is not known yet.
fn scope_button(
    id: impl Into<SharedString>,
    name: Option<SharedString>,
    selected: bool,
    cx: &mut App,
) -> TreeButton {
    let button = TreeButton::new(id.into())
        .selected(selected)
        .accessibility_label(name.clone().unwrap_or_else(|| "Project, loading".into()))
        .h(px(CONTROL))
        .min_w_0()
        .max_w(px(SETTINGS_SELECT_WIDTH))
        .px(px(SPACE_3))
        .py_0()
        .rounded(px(SPACE_1))
        .text_size(px(UI_TEXT))
        .line_height(px(16.))
        .bg(rgb(if selected { SELECTED } else { PANEL }))
        .text_color(rgb(if selected { TEXT } else { MUTED }))
        .hover(move |s| s.bg(rgb(if selected { SELECTED } else { HOVER })))
        .focus_visible(|s| s.border_1().border_color(rgb(ACCENT)));
    match name {
        Some(name) => button.child(truncated(name.to_string())),
        None => button.child(crate::ui::skeleton::bar(
            "project-name-loading",
            super::super::sidebar::PROJECT_NAME_WIDTH,
            cx,
        )),
    }
}

fn note(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(text.into())
}

fn project_path(id: u64, path: String) -> Stateful<Div> {
    let split = path.char_indices().rev().nth(27).map_or(0, |(at, _)| at);
    let (start, end) = path.split_at(split);
    div()
        .id(SharedString::from(format!("home-path-{id}")))
        .role(Role::Label)
        .aria_label(path.clone())
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .font_family("JetBrains Mono")
        .text_size(px(SMALL_TEXT))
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

fn digest(summary: &Summary) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_1))
        .child(note("Since you last looked").text_color(rgb(TEXT)))
        .children(
            summary
                .digest
                .iter()
                .map(|line| note(line.clone()).line_clamp(1).text_ellipsis()),
        )
        .when(summary.digest.is_empty(), |view| {
            view.child(note("No new updates."))
        })
}
