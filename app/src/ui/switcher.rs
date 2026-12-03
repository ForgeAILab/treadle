//! Go to Workspace (⌘P): one popup over the owner workspaces of every
//! project in the window, settled ones included.

use super::*;
use gpui_cn::{Input, InputEvent, InputState};
use gpui_kit::base::input;

/// Which workspaces the popup lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    All,
    /// One project's settled workspaces, from its sidebar "Search settled…" row.
    Settled(u64),
}

/// A project's "Search settled…" sidebar row asks its window for the
/// popup on that project's settled workspaces.
pub(in crate::ui) struct SearchSettled;
impl EventEmitter<SearchSettled> for Project {}

/// One project, in sidebar order, with the groups its sidebar shows.
pub(super) struct Source<'a> {
    pub project: u64,
    pub state: &'a State,
    pub groups: &'a WorkspaceGroups,
}

/// The open popup: its query field, scope and keyboard choice.
pub(super) struct Switcher {
    pub scope: Scope,
    pub input: Entity<InputState>,
    pub chosen: usize,
    pub scroll: UniformListScrollHandle,
    /// Focus to return to when the popup closes without a choice.
    pub restore: Option<FocusHandle>,
    pub _input: Subscription,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub project: u64,
    pub id: String,
    pub settled: bool,
    pub name: String,
    pub project_name: Option<String>,
    pub status: &'static str,
    haystack: String,
}

/// Rows scroll after this many.
const VISIBLE_ROWS: usize = 12;
const WIDTH: f32 = 560.;

/// Default, then active workspaces in sidebar order, project by project;
/// then settled workspaces from the sidebar's Settled lists, newest first.
pub(super) fn rows(sources: &[Source<'_>], scope: Scope) -> Vec<Row> {
    let several = scope == Scope::All && sources.len() > 1;
    let mut rows = Vec::new();
    if scope == Scope::All {
        for source in sources {
            let active = source
                .groups
                .active
                .iter()
                .filter_map(|id| source.state.workspace(id));
            for task in std::iter::once(&source.state.root).chain(active) {
                rows.push(row(source, task, several));
            }
        }
    }
    let mut settled: Vec<_> = sources
        .iter()
        .filter(|source| scope == Scope::All || scope == Scope::Settled(source.project))
        .flat_map(|source| {
            source
                .groups
                .settled
                .iter()
                .filter_map(|id| source.state.workspace(id))
                .map(move |task| (source, task))
        })
        .collect();
    // Each list is already newest first; a stable sort merges them and keeps
    // missing settle times last.
    settled.sort_by_key(|(_, task)| std::cmp::Reverse(task.settled_at));
    rows.extend(
        settled
            .into_iter()
            .map(|(source, task)| row(source, task, several)),
    );
    rows
}

fn row(source: &Source<'_>, task: &TaskInfo, several: bool) -> Row {
    let state = source.state;
    let module = state
        .modules
        .iter()
        .find(|module| module.id == task.module)
        .map(|module| module.title.as_str());
    let branch = task
        .branch
        .as_deref()
        .map(|branch| branch.strip_prefix("treadle/").unwrap_or(branch));
    let id = (task.id != "root").then_some(task.id.as_str());
    let haystack = [
        Some(crate::workspaces::full_workspace_name(task)),
        id,
        branch,
        Some(task.title.as_str()),
        module,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    Row {
        project: source.project,
        id: task.id.clone(),
        settled: task.settled,
        name: crate::workspaces::workspace_name(task),
        project_name: several.then(|| state.repo_name().to_owned()),
        status: task.workspace_status.short_name(),
        haystack,
    }
}

/// An empty query keeps every row; the order never changes.
pub(super) fn matching<'a>(rows: &'a [Row], query: &str) -> Vec<&'a Row> {
    rows.iter()
        .filter(|row| crate::picker::matches(&row.haystack, query))
        .collect()
}

impl Project {
    /// An active choice does what a click on its sidebar row does; a settled
    /// one opens its report.
    pub(super) fn go_to_workspace(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.state.as_ref().and_then(|state| state.workspace(id)) else {
            return;
        };
        if task.settled {
            // Selection reveals it in its Settled group.
            self.open_workspace_report(id, window, cx);
        } else if task.workspace_status.plan_pending() {
            self.open_plan_review(id.to_owned(), window, cx);
        } else {
            self.select(id, window, cx);
        }
    }
}

impl Attach {
    pub(super) fn open_switcher(
        &mut self,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        dismiss_tooltips(window, cx);
        // Opening again starts over, keeping the focus to return to.
        let restore = match self.switcher.take() {
            Some(switcher) => switcher.restore,
            None => window.focused(cx),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(scope)));
        let subscription =
            cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
                InputEvent::Change => {
                    if let Some(switcher) = &mut view.switcher {
                        switcher.chosen = 0;
                        switcher.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => view.choose_switcher_row(None, window, cx),
                _ => {}
            });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.switcher = Some(Switcher {
            scope,
            input,
            chosen: 0,
            scroll: UniformListScrollHandle::new(),
            restore,
            _input: subscription,
        });
        cx.notify();
    }

    fn close_switcher(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(switcher) = self.switcher.take() else {
            return;
        };
        if restore {
            if let Some(focus) = switcher.restore {
                focus.focus(window, cx);
            } else if let Some(project) = self.active() {
                project.update(cx, |project, cx| project.focus_terminal(window, cx));
            }
        }
        cx.notify();
    }

    /// The projects as the sidebar lists them: Home first, then window order.
    fn switcher_rows(&self, cx: &App) -> Vec<Row> {
        let Some(switcher) = &self.switcher else {
            return Vec::new();
        };
        let entries = self
            .projects
            .iter()
            .filter(|entry| entry.is_home())
            .chain(self.projects.iter().filter(|entry| !entry.is_home()));
        let projects: Vec<_> = entries
            .map(|entry| (entry.id, entry.view.read(cx)))
            .collect();
        let sources: Vec<_> = projects
            .iter()
            .filter_map(|(id, project)| {
                Some(Source {
                    project: *id,
                    state: project.state.as_ref()?,
                    groups: &project.workspace_groups,
                })
            })
            .collect();
        let query = switcher.input.read(cx).value();
        matching(&rows(&sources, switcher.scope), &query)
            .into_iter()
            .cloned()
            .collect()
    }

    fn move_switcher_choice(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.switcher_rows(cx).len();
        let Some(switcher) = &mut self.switcher else {
            return;
        };
        if count == 0 {
            return;
        }
        switcher.chosen = if down {
            (switcher.chosen + 1).min(count - 1)
        } else {
            switcher.chosen.saturating_sub(1)
        };
        switcher
            .scroll
            .scroll_to_item(switcher.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn choose_switcher_row(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chosen) = index.or(self.switcher.as_ref().map(|switcher| switcher.chosen)) else {
            return;
        };
        let rows = self.switcher_rows(cx);
        // Rows can shrink while open; the highlight then sits on the last one.
        let Some(row) = rows.get(chosen.min(rows.len().saturating_sub(1))).cloned() else {
            return;
        };
        let Some(project) = self
            .projects
            .iter()
            .find(|entry| entry.id == row.project)
            .map(|entry| entry.view.clone())
        else {
            return;
        };
        self.close_switcher(false, window, cx);
        self.commit_selection(row.project, window, cx);
        project.update(cx, |project, cx| {
            project.go_to_workspace(&row.id, window, cx)
        });
        cx.notify();
    }

    pub(super) fn switcher_popup(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let switcher = self.switcher.as_ref()?;
        let rows = Rc::new(self.switcher_rows(cx));
        let chosen = switcher.chosen.min(rows.len().saturating_sub(1));
        let viewport = f32::from(window.viewport_size().width);
        let width = WIDTH.min(viewport - 2. * SPACE_4).max(0.);
        let scope = match switcher.scope {
            Scope::All => None,
            Scope::Settled(project) => self
                .projects
                .iter()
                .find(|entry| entry.id == project)
                .and_then(|entry| entry.view.read(cx).state.as_ref())
                .map(|state| format!("Settled in {}", state.repo_name())),
        };
        let list = if rows.is_empty() {
            div()
                .h(px(ROW))
                .px(px(SPACE_2))
                .flex()
                .items_center()
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .child("No matching workspaces")
                .into_any_element()
        } else {
            let height = ROW * rows.len().min(VISIBLE_ROWS) as f32;
            let items = rows.clone();
            uniform_list(
                "switcher-rows",
                rows.len(),
                cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| view.switcher_row(&items[index], index, index == chosen, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&switcher.scroll)
            .h(px(height))
            .into_any_element()
        };
        Some(
            deferred(
                div()
                    .id("workspace-switcher")
                    .test_support()
                    .occlude()
                    .absolute()
                    .top(px(TITLE_HEIGHT + SPACE_1))
                    .left(px((viewport - width) / 2.))
                    .w(px(width))
                    .py(px(SPACE_1))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_1))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(ROW_RADIUS))
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(TEXT))
                    .capture_action(cx.listener(|view, _: &input::MoveUp, _, cx| {
                        cx.stop_propagation();
                        view.move_switcher_choice(false, cx);
                    }))
                    .capture_action(cx.listener(|view, _: &input::MoveDown, _, cx| {
                        cx.stop_propagation();
                        view.move_switcher_choice(true, cx);
                    }))
                    .capture_action(cx.listener(|view, _: &input::Escape, window, cx| {
                        cx.stop_propagation();
                        view.close_switcher(true, window, cx);
                    }))
                    .on_mouse_down_out(cx.listener(|view, _, window, cx| {
                        view.close_switcher(false, window, cx);
                    }))
                    .child(
                        div().px(px(SPACE_1)).child(
                            Input::new(&switcher.input)
                                .id("switcher-input")
                                .accessibility_label(placeholder(switcher.scope))
                                .prefix(Icon::from(IconName::Search).size(px(ICON)))
                                .cleanable(true)
                                .h(px(ROW)),
                        ),
                    )
                    .children(scope.map(|scope| {
                        div()
                            .id("switcher-scope")
                            .test_support()
                            .role(Role::Label)
                            .aria_label(scope.clone())
                            .px(px(SPACE_2 + ROW_INSET))
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(scope)
                    }))
                    .child(list),
            )
            .with_priority(200)
            .into_any_element(),
        )
    }

    fn switcher_row(
        &self,
        row: &Row,
        index: usize,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mark = self
            .projects
            .iter()
            .find(|entry| entry.id == row.project)
            .and_then(|entry| {
                let state = entry.view.read(cx).state.as_ref()?;
                let task = state.workspace(&row.id)?;
                let members = crate::workspaces::agents(state, &row.id);
                let task = crate::workspaces::workspace_presentation(task, &members);
                Some(crate::workspaces::workspace_mark(&task, PANEL))
            })
            .unwrap_or_else(div);
        let description = [
            Some(row.name.as_str()),
            row.project_name.as_deref(),
            Some(row.status),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        let row_element = tree_container(0, chosen)
            .flex_1()
            .id(SharedString::from(format!(
                "switcher-row-{}-{}",
                row.project, row.id
            )))
            .test_support()
            .role(Role::Button)
            .aria_label(description)
            .px(px(SPACE_2))
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, window, cx| {
                view.choose_switcher_row(Some(index), window, cx);
            }))
            .child(div().size(px(ICON)).flex_none().child(mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(truncated(row.name.clone()))
                    .children(row.project_name.clone().map(|name| {
                        div()
                            .flex_none()
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(name)
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(MUTED))
                    .child(row.status),
            );
        // List items size to their content; the row spans the list.
        div().w_full().flex().child(row_element).into_any_element()
    }
}

fn placeholder(scope: Scope) -> &'static str {
    match scope {
        Scope::All => "Go to workspace…",
        Scope::Settled(_) => "Search settled…",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::{module, state};
    use core::prelude::v1::test;

    fn owner(id: &str, settled_at: Option<u64>) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: format!("Task {id}"),
            settled: settled_at.is_some(),
            settled_at,
            workspace_status: crate::workspace_status::WorkspaceStatus::new(
                if settled_at.is_some() {
                    "settled"
                } else {
                    "working"
                },
            ),
            ..Default::default()
        }
    }

    fn project(repo: &str, tasks: Vec<TaskInfo>) -> (State, WorkspaceGroups) {
        let mut state = state(vec![], tasks);
        state.repo = repo.into();
        let mut groups = WorkspaceGroups::default();
        groups.sync(&state.tasks);
        (state, groups)
    }

    fn ids<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Vec<(u64, &'a str)> {
        rows.into_iter()
            .map(|row| (row.project, row.id.as_str()))
            .collect()
    }

    #[test]
    fn active_workspaces_of_every_project_come_before_settled_ones_newest_first() {
        let guest = TaskInfo {
            workspace: Some("a1".into()),
            ..owner("guest", None)
        };
        let (alpha, alpha_groups) = project(
            "/repo/alpha",
            vec![
                owner("a1", None),
                owner("old", Some(100)),
                guest,
                owner("a2", None),
                owner("new", Some(300)),
                TaskInfo {
                    settled: true,
                    ..owner("lost", None)
                },
            ],
        );
        let (beta, beta_groups) = project(
            "/repo/beta",
            vec![owner("b1", None), owner("mid", Some(200))],
        );
        let sources = [
            Source {
                project: 0,
                state: &alpha,
                groups: &alpha_groups,
            },
            Source {
                project: 1,
                state: &beta,
                groups: &beta_groups,
            },
        ];
        let rows = rows(&sources, Scope::All);
        assert_eq!(
            ids(&rows),
            [
                (0, "root"),
                (0, "a1"),
                (0, "a2"),
                (1, "root"),
                (1, "b1"),
                (0, "new"),
                (1, "mid"),
                (0, "old"),
                (0, "lost"),
            ]
        );
        let settled: Vec<_> = rows.iter().map(|row| row.settled).collect();
        assert_eq!(
            settled,
            [false, false, false, false, false, true, true, true, true]
        );
        assert_eq!(rows[0].name, "Default");
        assert_eq!(
            rows[1].name,
            crate::workspaces::workspace_name(&alpha.tasks[0])
        );
        assert_eq!(rows[1].status, "Working");
        assert_eq!(rows[5].status, "Settled");
        assert_eq!(ids(matching(&rows, "")), ids(&rows));
        assert_eq!(ids(matching(&rows, "   ")), ids(&rows));
    }

    #[test]
    fn project_names_show_only_with_several_projects_and_never_in_one_projects_settled_list() {
        let (alpha, alpha_groups) = project(
            "/repo/alpha",
            vec![owner("a1", None), owner("s1", Some(10))],
        );
        let (beta, beta_groups) =
            project("/repo/beta", vec![owner("b1", None), owner("s2", Some(20))]);
        let alpha_source = || Source {
            project: 0,
            state: &alpha,
            groups: &alpha_groups,
        };
        let both = [
            alpha_source(),
            Source {
                project: 1,
                state: &beta,
                groups: &beta_groups,
            },
        ];
        let shown = rows(&both, Scope::All);
        assert!(!shown.is_empty());
        for row in &shown {
            let expected = if row.project == 0 { "alpha" } else { "beta" };
            assert_eq!(row.project_name.as_deref(), Some(expected), "{}", row.id);
        }
        let single = rows(&[alpha_source()], Scope::All);
        assert_eq!(ids(&single), [(0, "root"), (0, "a1"), (0, "s1")]);
        assert!(single.iter().all(|row| row.project_name.is_none()));
        let settled = rows(&both, Scope::Settled(1));
        assert_eq!(ids(&settled), [(1, "s2")]);
        assert!(settled.iter().all(|row| row.project_name.is_none()));
    }

    #[test]
    fn queries_match_name_task_id_branch_without_prefix_title_and_module_title() {
        let target = TaskInfo {
            id: "t123".into(),
            label: Some("Nightly".into()),
            branch: Some("treadle/invoice-retry".into()),
            title: "Fix the billing export".into(),
            module: "payments".into(),
            ..owner("t123", None)
        };
        let decoy = TaskInfo {
            id: "t45".into(),
            branch: Some("treadle/dark-mode".into()),
            title: "Theme toggle".into(),
            module: "ui".into(),
            ..owner("t45", None)
        };
        let mut payments = module("payments", None);
        payments.title = "Payments service".into();
        let mut ui = module("ui", None);
        ui.title = "Interface".into();
        let mut state = state(vec![payments, ui], vec![target, decoy]);
        state.repo = "/repo/alpha".into();
        let mut groups = WorkspaceGroups::default();
        groups.sync(&state.tasks);
        let rows = rows(
            &[Source {
                project: 0,
                state: &state,
                groups: &groups,
            }],
            Scope::All,
        );
        assert_eq!(rows[1].name, "Nightly");
        for query in [
            "nightly",
            "t123",
            "invoice",
            "invoice-retry",
            "billing",
            "fix export",
            "payments",
            "service",
        ] {
            assert_eq!(ids(matching(&rows, query)), [(0, "t123")], "{query}");
        }
        assert_eq!(ids(matching(&rows, "dark")), [(0, "t45")]);
        assert_eq!(ids(matching(&rows, "default")), [(0, "root")]);
        assert!(matching(&rows, "treadle").is_empty());
        assert!(matching(&rows, "nothing here").is_empty());
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::project_store::Saved;
    use crate::ui::test_support::state;
    use crate::workbench;
    use crate::workspace_tabs::WorkspaceTabs;
    use core::prelude::v1::test;
    use gpui_kit::{TestAppContext, base::Root, test::TestWindowExt as _};

    fn owner(id: &str, title: &str, settled_at: Option<u64>) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: title.into(),
            settled: settled_at.is_some(),
            settled_at,
            workspace_status: crate::workspace_status::WorkspaceStatus::new(
                if settled_at.is_some() {
                    "settled"
                } else {
                    "working"
                },
            ),
            ..Default::default()
        }
    }

    fn alpha() -> Vec<TaskInfo> {
        let mut tasks = vec![owner("a1", "Login form", None)];
        for (index, word) in ["one", "two", "three", "four", "five"].iter().enumerate() {
            let id = format!("s{}", index + 1);
            tasks.push(owner(
                &id,
                &format!("Old work {word}"),
                Some(index as u64 + 1),
            ));
        }
        tasks
    }

    fn beta() -> Vec<TaskInfo> {
        vec![owner("b1", "Billing export", None)]
    }

    fn fixture(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Attach>) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            workbench::init(endpoint.clone(), cx);
            cx.bind_keys(crate::menu_bar::bindings());
        });
        let slot = Rc::new(RefCell::new(None));
        let result = slot.clone();
        let window = cx.open_window(size(px(1440.), px(920.)), move |window, cx| {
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
                    storage: None,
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
                for (repo, tasks) in [("/fixture/alpha", alpha()), ("/fixture/beta", beta())] {
                    let id =
                        view.create_entry(Some(repo.into()), false, endpoint.clone(), window, cx);
                    let entry = view.projects.iter_mut().find(|e| e.id == id).unwrap();
                    entry.loading = false;
                    entry.view.update(cx, |project, _| {
                        let mut state = state(vec![], tasks);
                        state.repo = repo.into();
                        project.workspace_groups.sync(&state.tasks);
                        project.state = Some(state);
                    });
                }
                Attach::menu_actions(window, cx);
                view
            });
            slot.replace(Some(attach.clone()));
            Root::new(attach, window, cx)
        });
        cx.run_until_parked();
        let attach = result.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            attach.update(cx, |view, cx| view.commit_selection(0, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        (window, attach)
    }

    fn project(attach: &Entity<Attach>, id: u64, cx: &mut TestAppContext) -> Entity<Project> {
        attach.read_with(cx, |view, _| {
            view.projects
                .iter()
                .find(|entry| entry.id == id)
                .unwrap()
                .view
                .clone()
        })
    }

    fn selection(attach: &Entity<Attach>, cx: &mut TestAppContext) -> (Option<u64>, String) {
        let project = attach.read_with(cx, |view, _| view.active().unwrap());
        let selected = project.read_with(cx, |project, _| project.selected.clone());
        (attach.read_with(cx, |view, _| view.selected), selected)
    }

    fn open(window: WindowHandle<Root>, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(window.into(), "cmd-p");
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn press(window: WindowHandle<Root>, key: &str, cx: &mut TestAppContext) {
        cx.update_window(window.into(), |_, window, cx| {
            window.press(key, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn type_query(window: WindowHandle<Root>, text: &str, cx: &mut TestAppContext) {
        cx.update_window(window.into(), |_, window, cx| {
            window.input(text, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn shown(window: WindowHandle<Root>, id: &str, cx: &mut TestAppContext) -> bool {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find(SharedString::from(id.to_owned())).is_some()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn cmd_p_lists_every_project_and_enter_selects_an_active_workspace_in_another(
        cx: &mut TestAppContext,
    ) {
        let (window, attach) = fixture(cx);
        open(window, cx);
        assert!(shown(window, "workspace-switcher", cx));
        for row in [
            "switcher-row-0-root",
            "switcher-row-0-a1",
            "switcher-row-1-root",
            "switcher-row-1-b1",
            "switcher-row-0-s5",
        ] {
            assert!(shown(window, row, cx), "{row}");
        }
        let (popup, row) = cx
            .update_window(window.into(), |_, window, _| {
                (
                    window.find("workspace-switcher").bounds(),
                    window.find("switcher-row-0-a1").bounds(),
                )
            })
            .unwrap();
        assert_eq!(popup.size.width, px(WIDTH));
        assert!(row.size.width >= popup.size.width - px(2. * (ROW_INSET + 1.)));
        assert_eq!(row.size.height, px(ROW));
        type_query(window, "billing", cx);
        assert!(shown(window, "switcher-row-1-b1", cx));
        assert!(!shown(window, "switcher-row-0-a1", cx));
        press(window, "enter", cx);
        assert!(!shown(window, "workspace-switcher", cx));
        assert_eq!(selection(&attach, cx), (Some(1), "b1".into()));
    }

    #[gpui_kit::test]
    fn arrow_keys_move_the_choice_and_escape_closes_without_selecting(cx: &mut TestAppContext) {
        let (window, attach) = fixture(cx);
        let before = selection(&attach, cx);
        open(window, cx);
        press(window, "down", cx);
        press(window, "down", cx);
        press(window, "up", cx);
        press(window, "escape", cx);
        assert!(!shown(window, "workspace-switcher", cx));
        assert_eq!(selection(&attach, cx), before);
        open(window, cx);
        press(window, "down", cx);
        press(window, "enter", cx);
        assert_eq!(selection(&attach, cx), (Some(0), "a1".into()));
    }

    #[gpui_kit::test]
    fn enter_on_a_settled_row_reveals_it_and_opens_its_report(cx: &mut TestAppContext) {
        let (window, attach) = fixture(cx);
        let alpha = project(&attach, 0, cx);
        assert!(!alpha.read_with(cx, |project, _| project.workspace_groups.settled_open()));
        open(window, cx);
        type_query(window, "s1", cx);
        assert!(shown(window, "switcher-row-0-s1", cx));
        assert!(!shown(window, "switcher-row-0-s2", cx));
        press(window, "enter", cx);
        assert_eq!(selection(&attach, cx), (Some(0), "s1".into()));
        alpha.read_with(cx, |project, _| {
            assert!(project.workspace_groups.settled_open());
            assert_eq!(
                project.tabs["s1"].selected.as_deref(),
                Some(WorkspaceTabs::report_id("s1").as_str())
            );
        });
        assert!(shown(window, "workspace-s1", cx));
    }

    #[gpui_kit::test]
    fn search_settled_opens_the_projects_settled_list_and_keeps_the_choice_as_a_fourth_row(
        cx: &mut TestAppContext,
    ) {
        let (window, attach) = fixture(cx);
        let alpha = project(&attach, 0, cx);
        alpha.update(cx, |project, cx| {
            project.workspace_groups.open_settled();
            cx.notify();
        });
        for row in ["workspace-s5", "workspace-s4", "workspace-s3"] {
            assert!(shown(window, row, cx), "{row}");
        }
        assert!(!shown(window, "workspace-s2", cx));
        assert!(!shown(window, "settled-show-more", cx));
        let label = cx
            .update_window(window.into(), |_, window, _| {
                window.find("settled-search").label().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(label.as_deref(), Some("Search settled, 5 workspaces"));
        cx.update_window(window.into(), |_, window, cx| {
            window.click("settled-search", cx)
        })
        .unwrap();
        cx.run_until_parked();
        assert!(shown(window, "workspace-switcher", cx));
        let scope = cx
            .update_window(window.into(), |_, window, _| {
                window.find("switcher-scope").label().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(scope.as_deref(), Some("Settled in alpha"));
        for row in [
            "switcher-row-0-root",
            "switcher-row-0-a1",
            "switcher-row-1-b1",
        ] {
            assert!(!shown(window, row, cx), "{row}");
        }
        for row in ["switcher-row-0-s5", "switcher-row-0-s1"] {
            assert!(shown(window, row, cx), "{row}");
        }
        type_query(window, "old one", cx);
        press(window, "enter", cx);
        assert_eq!(selection(&attach, cx), (Some(0), "s1".into()));
        for row in [
            "workspace-s5",
            "workspace-s4",
            "workspace-s3",
            "workspace-s1",
        ] {
            assert!(shown(window, row, cx), "{row}");
        }
        assert!(!shown(window, "workspace-s2", cx));
        let rows = cx
            .update_window(window.into(), |_, window, _| {
                ["workspace-s3", "workspace-s1", "settled-search"]
                    .map(|id| window.find(id).bounds().origin.y)
            })
            .unwrap();
        assert!(rows[0] < rows[1] && rows[1] < rows[2]);
        cx.update_window(window.into(), |_, window, cx| {
            alpha.update(cx, |project, cx| project.select_workspace("a1", window, cx))
        })
        .unwrap();
        assert!(!shown(window, "workspace-s1", cx));
    }
}
