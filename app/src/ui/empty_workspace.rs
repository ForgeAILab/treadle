//! The terminal area's landing page; actions share the tab-bar launch path.

use super::*;
use crate::workspaces::{self, AddTerminalAction};
#[path = "default_overview.rs"]
mod default_overview;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Variant {
    Default,
    Folder,
    Workspace,
    Setup,
}

pub(super) fn variant(
    task: Option<&TaskInfo>,
    tabs: Option<&WorkspaceTabs>,
    git: bool,
) -> Option<Variant> {
    let task = task?;
    if !task.settled && matches!(task.status.as_str(), "setting_up" | "setup_failed") {
        return Some(Variant::Setup);
    }
    // Default's pinned Overview hosts this page, so it doesn't count as an open tab.
    if task.settled
        || tabs.is_some_and(|tabs| tabs.tabs.iter().any(|tab| tab.kind != TabKind::Overview))
    {
        return None;
    }
    Some(if task.id == "root" {
        if git {
            Variant::Default
        } else {
            Variant::Folder
        }
    } else {
        Variant::Workspace
    })
}

pub(super) fn choices(
    agents: &[daemon::AgentChoice],
) -> impl Iterator<Item = (&daemon::AgentChoice, AddTerminalAction)> {
    workspaces::terminal_choices(agents).filter_map(|agent| {
        workspaces::add_terminal_action(&agent.name).map(|action| (agent, action))
    })
}

fn card_row_width(available: f32, card_width: f32, count: usize) -> f32 {
    let available = available.max(0.);
    let columns = (((available + SPACE_3) / (card_width + SPACE_3)) as usize)
        .max(1)
        .min(count);
    (columns as f32 * card_width + columns.saturating_sub(1) as f32 * SPACE_3).min(available)
}

fn shortcut_hints(width: f32, hints: &[(&'static str, &'static str)]) -> Div {
    div()
        .w(px(width))
        .max_w_full()
        .flex()
        .flex_col()
        .gap(px(SPACE_1))
        .children(hints.iter().map(|(action, keys)| {
            div()
                .flex()
                .justify_between()
                .gap(px(SPACE_3 * 2.))
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .child(*action)
                .child(*keys)
        }))
}

pub(super) fn card(id: impl Into<SharedString>, width: f32, height: f32) -> Button {
    Button::new(id.into())
        .ghost()
        .w(px(width))
        .max_w_full()
        .h(px(height))
        .min_h_0()
        .flex_none()
        .p(px(SPACE_3))
        .font_normal()
        .text_size(px(SMALL_TEXT))
        .line_height(relative(1.2))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(ROW_RADIUS))
        .hover(|style| style.bg(rgb(HOVER)))
        .focus_visible(|style| style.border_color(rgb(ACCENT)).bg(rgb(HOVER)))
}

impl Project {
    pub(super) fn empty_variant(&self) -> Option<Variant> {
        self.empty_variant_for(&self.selected)
    }
    pub(super) fn empty_variant_for(&self, workspace: &str) -> Option<Variant> {
        variant(
            self.state.as_ref()?.workspace(workspace),
            self.tabs.get(workspace),
            self.state.as_ref()?.git,
        )
    }

    /// A pane shows this page for Default's Overview tab, whatever else is open,
    /// and otherwise only when its workspace has no tabs.
    pub(super) fn shows_empty_page(
        &self,
        active: Option<&crate::panes::Tab>,
        workspace: &str,
    ) -> bool {
        if active.is_some_and(|tab| tab.id == WorkspaceTabs::OVERVIEW) {
            return self
                .state
                .as_ref()
                .and_then(|state| state.workspace(workspace))
                .is_some_and(|task| !task.settled);
        }
        self.empty_variant_for(workspace).is_some()
    }

    pub(super) fn focus_empty_page(&self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.empty_variant().is_some() {
            let focus = self.empty_focus.clone();
            window.on_next_frame(move |window, cx| focus.focus(window, cx));
        }
    }

    fn empty_agent_button(
        &self,
        task: &TaskInfo,
        agent: &daemon::AgentChoice,
        action: AddTerminalAction,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let workspace = task.id.clone();
        let name = agent.label.clone();
        let agent = agent.name.clone();
        let mut button = if compact {
            Button::new(SharedString::from(format!("empty-{agent}")))
                .ghost()
                .h(px(CONTROL))
                .min_h_0()
                .px(px(2.))
                .flex_none()
                .font_normal()
                .text_size(px(DETAIL_TEXT))
                .border_1()
                .border_color(transparent_black())
                .rounded(px(ROW_RADIUS))
                .focus_visible(|style| style.border_color(rgb(ACCENT)))
        } else {
            card(
                format!("empty-{agent}"),
                EMPTY_AGENT_WIDTH,
                EMPTY_AGENT_HEIGHT,
            )
        };
        if self
            .state
            .as_ref()
            .and_then(|state| workspaces::terminal_choices(&state.agents).next())
            .is_some_and(|first| first.name == agent)
        {
            button = button.track_focus(if compact {
                &self.empty_agent_focus
            } else {
                &self.empty_focus
            });
        }
        button
            .disabled(!self.terminal_choice_enabled(task, action.clone()))
            .accessibility_label(format!("Start {name} in {}", workspace_name(task)))
            .on_click(cx.listener(move |view, _, window, cx| {
                view.add_terminal_choice(&workspace, action.clone(), window, cx)
            }))
            .child(
                div()
                    .flex()
                    .when(!compact, |row| row.flex_col())
                    .items_center()
                    .justify_center()
                    .gap(px(if compact { 2. } else { SPACE_2 }))
                    .child(workspaces::agent_icon(Some(&agent)).size(px(if compact {
                        SPACE_3
                    } else {
                        CONTROL
                    })))
                    .child(name),
            )
    }

    fn empty_new_workspace_card(&self, project: &str, cx: &mut Context<Self>) -> Button {
        let title = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .text_size(px(UI_TEXT))
            .text_color(rgb(TEXT))
            .child(icon(IconName::FolderPlus))
            .child("New workspace");
        card(
            "empty-new-workspace",
            EMPTY_PROJECT_WIDTH,
            EMPTY_PROJECT_HEIGHT,
        )
        .items_start()
        .justify_start()
        .track_focus(&self.empty_focus)
        .accessibility_label(format!("New workspace for {project}"))
        .on_click(cx.listener(|view, _, window, cx| view.open_workspace_form(window, cx)))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(SPACE_2))
                .child(title)
                .child(div().whitespace_normal().text_color(rgb(MUTED)).child(
                    if self.state.as_ref().is_some_and(|state| !state.git) {
                        "Give agents a separate copy of this folder."
                    } else {
                        "Give agents a separate worktree and branch."
                    },
                )),
        )
    }

    fn empty_project_folder_card(
        &self,
        task: &TaskInfo,
        branch: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = Button::new("empty-choose-project-agent")
            .ghost()
            .w_full()
            .flex_1()
            .min_h_0()
            .p_0()
            .font_normal()
            .line_height(relative(1.2))
            .justify_start()
            .border_1()
            .border_color(transparent_black())
            .rounded(px(ROW_RADIUS))
            .focus_visible(|style| style.border_color(rgb(ACCENT)))
            .accessibility_label(format!(
                "Choose an agent to work in the project folder on {branch}, without isolation"
            ))
            .on_click(cx.listener(|view, _, window, cx| view.empty_agent_focus.focus(window, cx)))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(SPACE_1))
                    .child(
                        div()
                            .text_size(px(UI_TEXT))
                            .text_color(rgb(TEXT))
                            .child("Work in the project folder"),
                    )
                    .child(
                        div()
                            .whitespace_normal()
                            .line_clamp(2)
                            .text_size(px(SMALL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(if branch == "no git" {
                                "Agents work directly in this folder.".into()
                            } else {
                                format!("No isolation. Work runs on {branch}.")
                            }),
                    ),
            );
        div()
            .id("empty-project-folder")
            .role(Role::Group)
            .aria_label("Work in the project folder")
            .w(px(EMPTY_PROJECT_WIDTH))
            .max_w_full()
            .h(px(EMPTY_PROJECT_HEIGHT))
            .min_w_0()
            .flex_none()
            .p(px(SPACE_3))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(ROW_RADIUS))
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(heading)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .gap(px(SPACE_1))
                    .children(
                        choices(
                            self.state
                                .as_ref()
                                .map(|state| state.agents.as_slice())
                                .unwrap_or_default(),
                        )
                        .map(|(agent, action)| {
                            self.empty_agent_button(task, agent, action, true, cx)
                        }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn empty_workspace(
        &self,
        workspace: &str,
        pane_width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = &self.state else {
            return div().into_any_element();
        };
        let Some(task) = state.workspace(workspace) else {
            return div().into_any_element();
        };
        if matches!(task.status.as_str(), "setting_up" | "setup_failed") {
            return self.setup_workspace(task, cx);
        }
        let default = task.id == "root";
        let available = (f32::from(pane_width) - SPACE_3 * 4.).min(EMPTY_MAX_WIDTH);
        let action_width = if default {
            card_row_width(available, EMPTY_PROJECT_WIDTH, 2)
        } else {
            card_row_width(available, EMPTY_AGENT_WIDTH, choices(&state.agents).count())
        };
        let branch = if !state.git {
            "no git"
        } else {
            task.branch
                .as_deref()
                .unwrap_or(if default { "HEAD" } else { "No branch yet" })
        };
        let caption = format!(
            "{} · {branch}",
            if default {
                state.repo_name()
            } else {
                &task.title
            }
        );
        if default {
            // The Overview can't close, so ⌘W isn't offered here.
            let actions = div()
                .w(px(action_width))
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_stretch()
                .gap(px(SPACE_3))
                .child(self.empty_new_workspace_card(state.repo_name(), cx))
                .child(self.empty_project_folder_card(task, branch, cx))
                .into_any_element();
            let hints = shortcut_hints(action_width, &[("New shell", "⌘T"), ("Settings", "⌘,")]);
            return self.default_overview(state, caption, actions, hints, cx);
        }
        let actions = div()
            .w(px(action_width))
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(SPACE_3))
            .child(
                div()
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(MUTED))
                    .child("Start an agent in this workspace"),
            )
            .when(task.worktree.is_none(), |page| {
                page.child(
                    div()
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .child("Dispatch this task first to create its worktree."),
                )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(SPACE_3))
                    .children(choices(&state.agents).map(|(agent, action)| {
                        self.empty_agent_button(task, agent, action, false, cx)
                    })),
            )
            .into_any_element();
        div()
            .id("empty-workspace")
            .role(Role::Group)
            .aria_label(format!("Empty workspace: {caption}"))
            .size_full()
            .min_w_0()
            .min_h_0()
            .p(px(SPACE_3 * 2.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(EMPTY_MAX_WIDTH))
                    .min_w_0()
                    .my_auto()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(SPACE_3 * 2.))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(
                                div()
                                    .text_size(px(EMPTY_WORDMARK))
                                    .font_normal()
                                    .text_color(rgb(MUTED))
                                    .child("treadle"),
                            )
                            .child(
                                div()
                                    .id("empty-workspace-caption")
                                    .role(Role::Label)
                                    .aria_label(caption.clone())
                                    .w_full()
                                    .min_w_0()
                                    .text_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(rgb(MUTED))
                                    .child(caption),
                            ),
                    )
                    .child(actions)
                    .child(shortcut_hints(
                        action_width,
                        &[("New shell", "⌘T"), ("Settings", "⌘,"), ("Close tab", "⌘W")],
                    )),
            )
            .into_any_element()
    }

    fn setup_workspace(&self, task: &TaskInfo, cx: &mut Context<Self>) -> AnyElement {
        let failed =
            task.workspace_status.needs == Some(crate::workspace_status::Need::SetupFailed);
        let pending = self.workspace_ui.setup_pending.contains(&task.id);
        let detail = task.setup_error.clone().unwrap_or_else(|| {
            "Copying local files and running the setup command before starting the agent.".into()
        });
        div()
            .id("worktree-setup")
            .role(Role::Group)
            .aria_label(format!(
                "{}: {}",
                task.workspace_status.name.clone(),
                task.title
            ))
            .size_full()
            .min_w_0()
            .min_h_0()
            .p(px(SPACE_3 * 2.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(EMPTY_MAX_WIDTH))
                    .min_w_0()
                    .my_auto()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_3))
                    .child(
                        page_title(task.workspace_status.name.clone())
                            .id("setup-status")
                            .role(Role::Label)
                            .aria_label(task.workspace_status.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(SMALL_TEXT))
                            .text_color(rgb(MUTED))
                            .whitespace_normal()
                            .child(task.title.clone()),
                    )
                    .child(
                        div()
                            .id("setup-detail")
                            .role(Role::Label)
                            .aria_label(detail.clone())
                            .text_size(px(SMALL_TEXT))
                            .text_color(rgb(if failed { RED } else { MUTED }))
                            .whitespace_normal()
                            .child(detail),
                    )
                    .child(
                        div()
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(".treadle/setup.log"),
                    )
                    .when(!task.last_lines.is_empty(), |page| {
                        page.child(
                            div()
                                .id("setup-log-tail")
                                .role(Role::Group)
                                .aria_label("Setup log tail")
                                .w_full()
                                .min_w_0()
                                .max_h(px(EMPTY_PROJECT_HEIGHT * 2.))
                                .overflow_y_scroll()
                                .overflow_x_scroll()
                                .p(px(SPACE_3))
                                .bg(rgb(PANEL))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .rounded(px(ROW_RADIUS))
                                .font_family("JetBrains Mono")
                                .text_size(px(SMALL_TEXT))
                                .text_color(rgb(TEXT))
                                .children(task.last_lines.iter().enumerate().map(
                                    |(index, line)| {
                                        div()
                                            .id(SharedString::from(format!("setup-line-{index}")))
                                            .role(Role::Label)
                                            .aria_label(line.clone())
                                            .whitespace_nowrap()
                                            .child(line.clone())
                                    },
                                )),
                        )
                    })
                    .when(failed, |page| {
                        page.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .gap(px(SPACE_2))
                                .children(super::commands::setup_commands(task).into_iter().map(
                                    |(key, label, mutation)| {
                                        let mut button = Button::new(key)
                                            .outline()
                                            .label(label)
                                            .disabled(pending)
                                            .h(px(ROW))
                                            .px(px(SPACE_3))
                                            .text_size(px(SMALL_TEXT))
                                            .text_color(rgb(TEXT))
                                            .border_color(rgb(BORDER))
                                            .rounded(px(ROW_RADIUS))
                                            .focus_visible(|style| {
                                                style.border_color(rgb(ACCENT)).bg(rgb(HOVER))
                                            })
                                            .accessibility_label(format!(
                                                "{label} for {}",
                                                task.title
                                            ));
                                        if key == "retry-setup" {
                                            button = button.track_focus(&self.empty_focus);
                                        }
                                        button.on_click(cx.listener(move |view, _, window, cx| {
                                            view.task_command(mutation.clone(), window, cx)
                                        }))
                                    },
                                )),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn setup_states_take_the_center_before_an_agent_has_a_terminal() {
        for status in ["setting_up", "setup_failed"] {
            let task = crate::daemon::TaskInfo {
                id: "t1".into(),
                status: status.into(),
                ..Default::default()
            };
            assert_eq!(
                super::variant(Some(&task), None, true),
                Some(super::Variant::Setup)
            );
            assert!(!crate::workspaces::can_add_agent(&task));
            assert_eq!(
                crate::workspaces::status_label(status),
                if status == "setting_up" {
                    "Setting up"
                } else {
                    "Setup failed"
                }
            );
        }
    }
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn shortcut_and_card_spans_follow_the_same_width_at_wrap_boundaries() {
        assert_eq!(card_row_width(540., EMPTY_AGENT_WIDTH, 4), 484.);
        assert_eq!(card_row_width(484., EMPTY_AGENT_WIDTH, 4), 484.);
        assert_eq!(card_row_width(483., EMPTY_AGENT_WIDTH, 4), 360.);
        assert_eq!(card_row_width(359., EMPTY_AGENT_WIDTH, 4), 236.);
        assert_eq!(card_row_width(235., EMPTY_AGENT_WIDTH, 4), 112.);
        assert_eq!(card_row_width(100., EMPTY_AGENT_WIDTH, 4), 100.);
        assert_eq!(card_row_width(540., EMPTY_PROJECT_WIDTH, 2), 492.);
        assert_eq!(card_row_width(491., EMPTY_PROJECT_WIDTH, 2), 240.);
        assert_eq!(card_row_width(540., EMPTY_PROJECT_WIDTH, 1), 240.);
    }

    #[test]
    fn page_variant_depends_on_open_tabs_and_workspace_kind() {
        let mut task = TaskInfo {
            id: "root".into(),
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        assert_eq!(
            variant(Some(&task), Some(&tabs), true),
            Some(Variant::Default)
        );
        assert_eq!(
            variant(Some(&task), Some(&tabs), false),
            Some(Variant::Folder)
        );
        tabs.sync_overview(true);
        assert_eq!(
            variant(Some(&task), Some(&tabs), true),
            Some(Variant::Default),
            "Default's Overview hosts the page"
        );
        tabs.add_file("file:one".into(), "main.rs".into(), "src/main.rs".into());
        assert_eq!(variant(Some(&task), Some(&tabs), true), None);
        tabs = WorkspaceTabs::default();
        task.id = "t1".into();
        assert_eq!(
            variant(Some(&task), Some(&tabs), true),
            Some(Variant::Workspace)
        );
        task.has_terminal = true;
        task.status = "idle".into();
        tabs.sync_agents(&[&task]);
        assert_eq!(variant(Some(&task), Some(&tabs), true), None);
        task.has_terminal = false;
        task.status = "exited".into();
        tabs.sync_agents(&[&task]);
        assert_eq!(
            variant(Some(&task), Some(&tabs), true),
            Some(Variant::Workspace)
        );
        task.settled = true;
        assert_eq!(variant(Some(&task), Some(&tabs), true), None);
        assert_eq!(variant(None, None, true), None);
    }

    #[test]
    fn agent_buttons_use_the_add_menus_actions() {
        let mut agents = super::super::test_support::agents();
        agents
            .iter_mut()
            .find(|agent| agent.name == "smith")
            .unwrap()
            .installed = false;
        let choices = choices(&agents).collect::<Vec<_>>();
        assert_eq!(
            choices
                .iter()
                .map(|(agent, _)| agent.name.as_str())
                .collect::<Vec<_>>(),
            ["claude", "codex", "grok", "pi", "custom", "shell"]
        );
        for (agent, action) in choices {
            assert_eq!(Some(action), workspaces::add_terminal_action(&agent.name));
        }
    }

    #[gpui_kit::test]
    fn registry_launcher_wraps_grok_pi_and_custom_tiles_and_hides_missing_agents(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, test::TestWindowExt as _};
        struct Launcher(Entity<Project>);
        impl Render for Launcher {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .update(cx, |view, cx| view.empty_workspace("t1", px(310.), cx))
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/tmp/treadle-launcher-test.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let window = cx.open_window(size(px(310.), px(700.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut project = Project::new(endpoint, None, None, window, cx);
                let task = TaskInfo {
                    id: "t1".into(),
                    title: "Workspace".into(),
                    worktree: Some("/fixture".into()),
                    status: "idle".into(),
                    ..Default::default()
                };
                let mut state = super::super::test_support::state(vec![], vec![task]);
                state
                    .agents
                    .iter_mut()
                    .find(|agent| agent.name == "smith")
                    .unwrap()
                    .installed = false;
                project.state = Some(state);
                project
            });
            let host = cx.new(|_| Launcher(project));
            Root::new(host, window, cx)
        });
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("empty-smith").is_none());
            let first = window.find("empty-claude");
            for name in ["grok", "pi", "custom", "shell"] {
                let tile = window.find(SharedString::from(format!("empty-{name}")));
                assert!(tile.visible());
                assert!(tile.bounds().top() > first.bounds().top());
                assert!(tile.bounds().left() >= px(0.));
                assert!(tile.bounds().right() <= px(310.));
            }
        })
        .unwrap();
    }
}
