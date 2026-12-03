use super::*;
use crate::workspaces;

#[path = "busy_pulse.rs"]
mod busy_pulse;

#[path = "spec_graph.rs"]
mod spec_graph;

#[path = "graph_view.rs"]
mod graph_view;

#[cfg(target_os = "macos")]
#[path = "native_appearance_fixture.rs"]
mod native_appearance_fixture;

#[cfg(test)]
use spec_tree::plan_rows;
use spec_tree::{
    PlanRow, UNASSIGNED, collapsed_specs, kind_label, spec_row_text, spec_row_tooltip,
    visible_plan_rows,
};

impl Project {
    pub(super) fn specs(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "macos")]
        native_appearance_fixture::apply();
        let mut content = div().py(px(SPACE_1));
        let graph = self.spec_expansion.graph();
        if let Some(state) = self.state.as_ref().filter(|_| !graph) {
            let collapsed = collapsed_specs(state, &self.spec_expansion);
            let activities = spec_tree::spec_activities(state);
            for row in visible_plan_rows(state, &collapsed) {
                let child = match row {
                    PlanRow::Module(node, depth) => self.plan_spec(
                        node,
                        depth,
                        !collapsed.contains(&node.id),
                        activities.get(node.id.as_str()),
                        window,
                        cx,
                    ),
                    PlanRow::Task(task, depth) => self.plan_task(task, depth, window, cx),
                    PlanRow::Settled {
                        parent,
                        count,
                        depth,
                    } => self.plan_settled(parent, count, depth, window, cx),
                    PlanRow::Unassigned(depth) => {
                        let open = !collapsed.contains(UNASSIGNED);
                        let toggle =
                            move |view: &mut Self,
                                  _: &ClickEvent,
                                  window: &mut Window,
                                  cx: &mut Context<Self>| {
                                view.spec_expansion.toggle(UNASSIGNED);
                                dismiss_tooltips(window, cx);
                                cx.stop_propagation();
                                cx.notify();
                            };
                        tree_row(
                            depth,
                            false,
                            TreeButton::new("unassigned-label")
                                .accessibility_label(format!(
                                    "Unassigned tasks, {}",
                                    expanded(open)
                                ))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.spec_expansion.select(UNASSIGNED);
                                    dismiss_tooltips(window, cx);
                                    cx.notify();
                                })),
                            Some(
                                disclosure_button(
                                    "unassigned-disclosure",
                                    open,
                                    format!("Unassigned, {}", expanded(open)),
                                )
                                .on_click(cx.listener(toggle)),
                            ),
                            icon(IconName::Folder),
                            "Unassigned",
                            div(),
                        )
                        .id("unassigned-row")
                        .managed_tooltip_with(
                            Some(Placement::Bottom),
                            move |cx| {
                                LiveTooltip::build(TooltipText::Label("Unassigned tasks"), cx)
                            },
                            window,
                            cx,
                        )
                        .into_any_element()
                    }
                };
                content = content.child(child);
            }
            if !state.modules.iter().any(|node| node.path.is_some()) {
                content = content.child(empty("No specs yet.")).child(empty(
                    "Any agent can set up this project with treadle spec.",
                ));
            }
        } else if !graph && self.awaiting_server() {
            content = content.child(super::skeleton::tree_rows("specs-loading", 0, cx));
        }
        div()
            .id("specs-panel")
            .test_support()
            .role(Role::Group)
            .aria_label(format!(
                "Specs for {}",
                self.state
                    .as_ref()
                    .map(|state| state.name.as_str())
                    .unwrap_or("project")
            ))
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.specs_view_switch(cx))
            .child(if graph {
                self.specs_graph(window, cx)
            } else {
                scroll_view("plan-tree".into(), &self.specs_scroll, content).into_any_element()
            })
    }

    fn specs_view_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let graph = self.spec_expansion.graph();
        div().flex_none().px(px(SPACE_2)).py(px(SPACE_1)).child(
            div()
                .id("specs-view-switch")
                .test_support()
                .role(Role::Group)
                .aria_label("Specs view")
                .w_full()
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
                .children(
                    [
                        (false, "specs-view-tree", "Tree"),
                        (true, "specs-view-graph", "Graph"),
                    ]
                    .map(|(value, id, label)| {
                        div().flex_1().min_w_0().child(
                            crate::picker::scope_button(id, label, graph == value, false)
                                .accessibility_label(label)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.spec_expansion.set_graph(value);
                                    dismiss_tooltips(window, cx);
                                    cx.notify();
                                })),
                        )
                    }),
                ),
        )
    }

    fn plan_spec(
        &self,
        node: &Module,
        depth: usize,
        open: bool,
        activity: Option<&spec_tree::SpecActivity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self
            .panes
            .active()
            .and_then(|tab| self.spec_tabs.get(&tab.id))
            .is_some_and(|tab| tab.read(cx).structural_id() == Some(node.id.as_str()));
        let id = node.id.clone();
        let preview_node = node.clone();
        let title = spec_row_text(node);
        let label = title.clone();
        let has_children = self
            .state
            .as_ref()
            .is_some_and(|state| spec_tree::spec_has_children(node, state));
        let disclosure = has_children.then(|| {
            disclosure_button(
                format!("spec-disclosure-{id}"),
                open,
                format!(
                    "{} {}, {}",
                    kind_label(node.kind.as_deref()),
                    node.title,
                    expanded(open)
                ),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                view.spec_expansion.toggle(&id);
                dismiss_tooltips(window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
        });
        let mut tag = node
            .status
            .as_deref()
            .filter(|status| matches!(*status, "draft" | "stale" | "deprecated"))
            .map(|status| {
                div()
                    .id(SharedString::from(format!("spec-status-{}", node.id)))
                    .role(Role::Label)
                    .aria_label(format!("Spec status: {status}"))
                    .test_support()
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(if status == "stale" { AMBER } else { MUTED }))
                    .when(status == "deprecated", |tag| tag.line_through())
                    .child(status.to_owned())
                    .into_any_element()
            });
        let count = self.memory.read(cx).count(&node.id);
        let area = node.id.clone();
        if count > 0 {
            tag = Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(tag)
                    .child(
                        TreeButton::new(SharedString::from(format!("spec-memory-{}", node.id)))
                            .role(Role::Button)
                            .aria_label(format!("{count} memory notes"))
                            .managed_tooltip("Memory notes", window, cx)
                            .cursor_pointer()
                            .border_0()
                            .py_0()
                            .min_h_0()
                            .rounded_full()
                            .px(px(SPACE_1))
                            .text_size(px(DETAIL_TEXT))
                            .bg(rgb(SELECTED))
                            .focus_visible(|style| style.bg(rgb(HOVER)))
                            .text_color(rgb(ACCENT))
                            .child(count.to_string())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                crate::workbench::show_memory(area.clone(), cx);
                            }),
                    )
                    .into_any_element(),
            );
        }
        if let Some(activity) = activity {
            let hint = activity.summary();
            tag = Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(tag)
                    .child(
                        spec_status_mark(
                            format!("module-pulse-{}", node.id),
                            "●",
                            if activity.colour() == crate::workspace_status::ColourRole::Amber {
                                AMBER
                            } else {
                                ACCENT
                            },
                            window,
                            cx,
                        )
                        .id(SharedString::from(format!("spec-activity-{}", node.id)))
                        .role(Role::Label)
                        .aria_label(hint)
                        .test_support()
                        .managed_tooltip(hint, window, cx),
                    )
                    .into_any_element(),
            );
        }
        let hint = spec_row_tooltip(node);
        tree_row(
            depth,
            selected,
            TreeButton::new(SharedString::from(format!("plan-spec-{}", node.id)))
                .accessibility_label(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    dismiss_tooltips(window, cx);
                    if let Some(state) = &view.state {
                        spec_tree::open_ancestors(
                            state,
                            &preview_node.id,
                            &mut view.spec_expansion,
                        );
                    }
                    view.open_spec_tab(preview_node.clone(), window, cx);
                    cx.notify();
                })),
            disclosure,
            status_marks::observed_icon(icon(spec_tree::spec_icon(node.kind.as_deref()))),
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .when(node.status.as_deref() == Some("deprecated"), |label| {
                    label.text_color(rgb(MUTED)).line_through()
                })
                .child(title),
            trailing(tag, None),
        )
        .id(SharedString::from(format!("spec-row-{}", node.id)))
        .test_support()
        .managed_tooltip_with(
            Some(Placement::Bottom),
            move |cx| LiveTooltip::build(TooltipText::Name(hint.clone()), cx),
            window,
            cx,
        )
        .into_any_element()
    }

    fn plan_settled(
        &self,
        parent: &str,
        count: usize,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = spec_tree::settled_group_id(parent);
        let open = self.spec_expansion.is_open(&id);
        let hint = "Settled tasks";
        let label = format!("Settled ({count}), {}", expanded(open));
        let select_id = id.clone();
        let toggle_id = id.clone();
        tree_row(
            depth,
            false,
            TreeButton::new(SharedString::from(format!("plan-settled-{id}")))
                .accessibility_label(label.clone())
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.spec_expansion.select(&select_id);
                    dismiss_tooltips(window, cx);
                    cx.notify();
                })),
            Some(
                disclosure_button(format!("plan-settled-disclosure-{id}"), open, label).on_click(
                    cx.listener(move |view, _, window, cx| {
                        view.spec_expansion.toggle(&toggle_id);
                        dismiss_tooltips(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
            ),
            icon(IconName::Archive).text_color(rgb(MUTED)),
            div()
                .text_color(rgb(MUTED))
                .child(format!("Settled ({count})")),
            div(),
        )
        .id(SharedString::from(format!("plan-settled-row-{id}")))
        .managed_tooltip_with(
            Some(Placement::Bottom),
            move |cx| LiveTooltip::build(TooltipText::Label(hint), cx),
            window,
            cx,
        )
        .into_any_element()
    }

    fn plan_task(
        &self,
        task: &TaskInfo,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id.clone();
        let selected = spec_tree::selected_task(&self.selected, self.tabs.get(&self.selected))
            == Some(id.as_str());
        let review = self
            .state
            .as_ref()
            .and_then(|state| spec_tree::task_review(state, task));
        let has_children = !task.steps.is_empty() || review.is_some();
        let pending = task.workspace_status.plan_pending();
        let open = has_children && (pending || self.task_expansion.is_open(&id));
        let group = SharedString::from(format!("plan-actions-{id}"));
        let send_back_id = id.clone();
        let actions = div().flex().items_center().gap(px(SPACE_1)).child(
            div()
                .flex()
                .opacity(if selected { 1. } else { 0. })
                .group_hover(group.clone(), |style| style.opacity(1.))
                .child(
                    Button::new(SharedString::from(format!("send-back-plan-{id}")))
                        .ghost()
                        .icon(icon(IconName::Undo))
                        .w(px(CONTROL))
                        .h(px(CONTROL))
                        .accessibility_label("Send back")
                        .disabled(self.workspace_ui.plan_pending.contains(&id))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            cx.stop_propagation();
                            view.open_plan_note(
                                send_back_id.clone(),
                                None,
                                String::new(),
                                window,
                                cx,
                            );
                        })),
                ),
        );
        let disclosure_id = id.clone();
        let disclosure = has_children.then(|| {
            disclosure_button(
                format!("task-disclosure-{id}"),
                open,
                format!("Task {}, {}", task.title, expanded(open)),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                view.task_expansion.toggle(&disclosure_id);
                dismiss_tooltips(window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
        });
        let tooltip_owner = cx.weak_entity();
        let tooltip_id = task.id.clone();
        let input = input_mark(task, "tree", window, cx);
        let row = tree_row(
            depth,
            selected,
            TreeButton::new(SharedString::from(format!("plan-task-{id}")))
                .accessibility_label(workspace_description(task))
                .on_click(cx.listener(move |view, _, window, cx| {
                    dismiss_tooltips(window, cx);
                    view.open_workspace_for_need(&id, window, cx);
                })),
            disclosure,
            status_tooltip_enabled(
                spec_task_status(task, window, cx),
                task,
                self.icon_tooltips.borrow().sidebar_pause.is_none()
                    && !self
                        .spec_task_menus
                        .get(&task.id)
                        .is_some_and(|menu| menu.read(cx).is_open()),
                window,
                cx,
            ),
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .min_w_0()
                .child(truncated(workspaces::workspace_name(task).to_owned()))
                .when(
                    pending
                        || matches!(
                            task.workspace_status.key.as_str(),
                            "no_plan" | "awaiting_you"
                        ),
                    |label| {
                        label.child(
                            div()
                                .flex_none()
                                .text_size(px(DETAIL_TEXT))
                                .text_color(rgb(task.workspace_status.color()))
                                .child(task.workspace_status.name.clone()),
                        )
                    },
                ),
            if pending {
                actions.into_any_element()
            } else {
                trailing(input, Some(&task.progress)).into_any_element()
            },
        )
        .id(SharedString::from(format!("task-row-{}", task.id)))
        .group(group)
        .managed_tooltip_with(
            Some(Placement::Bottom),
            move |cx| {
                LiveTooltip::build(
                    TooltipText::SpecTask(tooltip_owner.clone(), tooltip_id.clone()),
                    cx,
                )
            },
            window,
            cx,
        );
        let row = if let Some(menu) = self.spec_task_menus.get(&task.id) {
            let owner = cx.weak_entity();
            let task_id = task.id.clone();
            ContextMenu::new(
                SharedString::from(format!("spec-task-menu-{task_id}")),
                menu,
            )
            .menu_width(px(220.))
            .items(move |window, cx| {
                dismiss_tooltips(window, cx);
                commands::workspace_menu_items(owner.clone(), &task_id, cx)
            })
            .child(row)
            .into_any_element()
        } else {
            row.into_any_element()
        };
        let mut content = div().child(row);
        if open {
            for step in &task.steps {
                let workspace = task.id.clone();
                let (mark, color) =
                    step_appearance(&step.status, workspaces::activity_status(task));
                let hint = spec_tree::step_hint(step);
                let row = tree_row(
                    depth + 1,
                    false,
                    TreeButton::new(SharedString::from(format!(
                        "plan-step-{}-{}",
                        task.id, step.id
                    )))
                    .accessibility_label(crate::short_text::clip(
                        &format!("Step {}: {}, {}", step.id, step.title, step.status),
                        crate::short_text::Limit::Row,
                    ))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        dismiss_tooltips(window, cx);
                        view.select(&workspace, window, cx);
                    })),
                    None,
                    status_mark(mark, color),
                    crate::short_text::clip(
                        &format!("{}. {}", step.id, step.title),
                        crate::short_text::Limit::Row,
                    ),
                    div(),
                )
                .id(SharedString::from(format!(
                    "step-row-{}-{}",
                    task.id, step.id
                )))
                .managed_tooltip_with(
                    Some(Placement::Bottom),
                    move |cx| LiveTooltip::build(TooltipText::Name(hint.clone()), cx),
                    window,
                    cx,
                );
                let row = if pending && step.status == "pending" {
                    if let Some(menu) = self
                        .workspace_ui
                        .step_menus
                        .get(&format!("{}.{}", task.id, step.id))
                    {
                        let owner = cx.weak_entity();
                        let task_id = task.id.clone();
                        let step_id = step.id.clone();
                        let title = step.title.clone();
                        ContextMenu::new(
                            SharedString::from(format!("step-menu-{task_id}-{step_id}")),
                            menu,
                        )
                        .items(move |_, _| {
                            let rename_owner = owner.clone();
                            let rename_task = task_id.clone();
                            let rename_step = step_id.clone();
                            let rename_title = title.clone();
                            let remove_owner = owner.clone();
                            let remove_task = task_id.clone();
                            let remove_step = step_id.clone();
                            vec![
                                crate::command_menu::item("rename-step", "Rename")
                                    .on_select(move |window, cx| {
                                        let _ = rename_owner.update(cx, |view, cx| {
                                            view.open_plan_note(
                                                rename_task.clone(),
                                                Some(rename_step.clone()),
                                                rename_title.clone(),
                                                window,
                                                cx,
                                            )
                                        });
                                    })
                                    .into(),
                                crate::command_menu::item("remove-step", "Remove")
                                    .on_select(move |window, cx| {
                                        let _ = remove_owner.update(cx, |view, cx| {
                                            view.plan_mutation(
                                                remove_task.clone(),
                                                daemon::Mutation::RemoveStep {
                                                    task: remove_task.clone(),
                                                    step: remove_step.clone(),
                                                },
                                                window,
                                                cx,
                                            )
                                        });
                                    })
                                    .into(),
                            ]
                        })
                        .child(row)
                        .into_any_element()
                    } else {
                        row.into_any_element()
                    }
                } else {
                    row.into_any_element()
                };
                content = content.child(row);
            }
            if let Some(review) = review {
                content = content.child(self.plan_review(task, review, depth + 1, window, cx));
            }
        }
        content.into_any_element()
    }

    fn plan_review(
        &self,
        task: &TaskInfo,
        review: spec_tree::TaskReview<'_>,
        depth: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id.clone();
        let tooltip_id = id.clone();
        let owner = cx.weak_entity();
        let (mark, color) = match review.state {
            "running" => ("◐", ACCENT),
            "passed" => ("✓", GREEN),
            "changes" => ("!", AMBER),
            "failed" => ("×", RED),
            _ => ("○", MUTED),
        };
        tree_row(
            depth,
            false,
            TreeButton::new(SharedString::from(format!("plan-review-{id}")))
                .accessibility_label(review.hint())
                .on_click(cx.listener(move |view, _, window, cx| {
                    let selection = view
                        .state
                        .as_ref()
                        .and_then(|state| {
                            state.tasks.iter().find(|task| task.id == id).map(|task| {
                                match spec_tree::review_selection(state, task) {
                                    spec_tree::ReviewSelection::Agent(id) => (id.to_owned(), false),
                                    spec_tree::ReviewSelection::Report(id) => (id.to_owned(), true),
                                }
                            })
                        })
                        .unwrap_or_else(|| (id.clone(), true));
                    dismiss_tooltips(window, cx);
                    if selection.1 {
                        view.open_workspace_report(&selection.0, window, cx);
                    } else {
                        view.select(&selection.0, window, cx);
                    }
                })),
            None,
            status_mark(mark, color),
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .min_w_0()
                .child("Review")
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .overflow_hidden()
                        .text_size(px(DETAIL_TEXT))
                        .text_color(rgb(MUTED))
                        .child(review.label().to_owned()),
                ),
            div(),
        )
        .id(SharedString::from(format!("review-row-{}", task.id)))
        .managed_tooltip_with(
            Some(Placement::Bottom),
            move |cx| {
                LiveTooltip::build(TooltipText::Review(owner.clone(), tooltip_id.clone()), cx)
            },
            window,
            cx,
        )
        .into_any_element()
    }
}

pub(super) fn status(value: &crate::workspace_status::WorkspaceStatus) -> Div {
    div()
        .w(px(ICON))
        .flex_none()
        .children((!value.glyph().is_empty()).then(|| {
            status_mark(value.glyph(), value.color())
                .id("status-mark")
                .test_support()
        }))
}

pub(super) fn task_status(task: &TaskInfo, background: u32) -> Div {
    if task.workspace_status.glyph().is_empty() {
        workspaces::icon_with_badge_hint(
            workspaces::agent_icon(task.agent.as_deref()),
            workspaces::badge_color(BadgeRow::Agent, Activity::Working),
            background,
            task.workspace_status.short_name().into(),
        )
    } else {
        status(&workspaces::attention_presentation(
            task,
            &task.workspace_status,
        ))
    }
}

fn input_mark(
    task: &TaskInfo,
    surface: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    use crate::plan_expansion::spec_input::SpecInputState;
    if task.dispatched_at.is_some() || task.settled {
        return None;
    }
    let id = SharedString::from(format!("spec-input-{surface}-{}", task.id));
    match &task.input_state {
        SpecInputState::Waiting { .. } => {
            let hint = task.input_state.hint().unwrap();
            Some(
                div()
                    .id(id)
                    .test_support()
                    .role(Role::Image)
                    .aria_label(hint.clone())
                    .flex_none()
                    .child(icon(IconName::Clock).text_color(rgb(MUTED)))
                    .managed_tooltip(hint, window, cx)
                    .into_any_element(),
            )
        }
        SpecInputState::Blocked { reason } => {
            Some(crate::ui::kit::ErrorMark::new(id, reason.clone()).into_any_element())
        }
        _ => None,
    }
}

fn spec_task_status(task: &TaskInfo, window: &mut Window, cx: &mut App) -> Div {
    let glyph = task.workspace_status.glyph();
    let color = match task.workspace_status.key.as_str() {
        "fixing" => GREEN,
        "retrying" => MUTED,
        _ => task.workspace_status.color(),
    };
    div().w(px(ICON)).flex_none().child(
        spec_status_mark(
            format!("task-pulse-{}", task.id),
            if glyph.is_empty() { "●" } else { glyph },
            workspaces::attention_colour(task, color),
            window,
            cx,
        )
        .id("status-mark")
        .test_support(),
    )
}

fn spec_status_mark(
    id: String,
    mark: &'static str,
    color: u32,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    if busy_pulse::breathes(mark, color) {
        div()
            .w(px(ICON))
            .flex_none()
            .child(busy_pulse::dot(id, color, window, cx))
    } else {
        status_mark(mark, color)
    }
}

pub(super) fn status_tooltip_enabled(
    mark: Div,
    task: &TaskInfo,
    enabled: bool,
    window: &mut Window,
    cx: &mut Context<Project>,
) -> impl IntoElement {
    let owner = cx.weak_entity();
    let id = task.id.clone();
    mark.id("workspace-status-glyph")
        .role(Role::Label)
        .aria_label(task.workspace_status.short_name())
        .test_support()
        .when(enabled, |mark| {
            mark.managed_tooltip_with(
                Some(Placement::Bottom),
                move |cx| LiveTooltip::build(TooltipText::Status(owner.clone(), id.clone()), cx),
                window,
                cx,
            )
        })
}

fn status_mark(mark: &'static str, color: u32) -> Div {
    status_marks::observed_glyph(mark, color)
}

#[cfg(test)]
impl Project {
    pub(super) fn contract_spec_row(
        &self,
        review: bool,
        task: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.as_ref().unwrap();
        let owner = &state.tasks[0];
        if review {
            self.plan_review(
                owner,
                spec_tree::task_review(state, owner).unwrap(),
                0,
                window,
                cx,
            )
        } else if task {
            self.plan_task(owner, 0, window, cx)
        } else {
            let node = &state.modules[0];
            let activity = spec_tree::spec_activities(state);
            self.plan_spec(node, 0, true, activity.get(node.id.as_str()), window, cx)
        }
    }
}

fn step_appearance(step: &str, task: &str) -> (&'static str, u32) {
    // Done is a check; pending is hollow. Both started/in_progress are filled
    // only while the task is working, and hollow otherwise (never a grey dot).
    match step {
        "done" => ("✓", GREEN),
        "in_progress" | "started" if task == "working" => ("●", ACCENT),
        _ => ("○", MUTED),
    }
}

#[cfg(test)]
pub(super) fn glyph(status: &str) -> &'static str {
    crate::workspace_status::definition(status).glyph
}
#[cfg(test)]
pub(super) fn status_color(status: &str) -> u32 {
    crate::workspace_status::WorkspaceStatus::new(status).color()
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{module, state, task};
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    struct InputHost(Entity<Project>, TaskInfo);
    impl Render for InputHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0
                .update(cx, |project, cx| project.plan_task(&self.1, 0, window, cx))
        }
    }

    #[gpui_kit::test]
    fn input_marks_are_in_the_trailing_group_before_the_count(cx: &mut TestAppContext) {
        use crate::plan_expansion::spec_input::SpecInputState;
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(420.), px(100.)), |window, cx| {
            let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            let host = cx.new(|_| {
                InputHost(
                    project,
                    TaskInfo {
                        id: "waiting".into(),
                        title: "Waiting task".into(),
                        progress: daemon::Progress { done: 0, total: 2 },
                        input_state: SpecInputState::Waiting {
                            name: "Core inputs".into(),
                        },
                        ..Default::default()
                    },
                )
            });
            *saved.borrow_mut() = Some(host.clone());
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let mark = window.find("spec-input-tree-waiting");
            assert_eq!(mark.label(), Some("Waiting for Core inputs"));
            let count = window.find("tree-progress").bounds();
            assert!(mark.bounds().right() <= count.left());
            assert!(
                mark.bounds().left() > px(320.),
                "mark must stay at the right edge"
            );
            slot.borrow().as_ref().unwrap().update(cx, |host, cx| {
                host.1.input_state = SpecInputState::Blocked {
                    reason: "Core was settled without merging".into(),
                };
                cx.notify();
            });
            window.render_frame(cx);
            let mark = window.find("spec-input-tree-waiting");
            assert_eq!(
                mark.label(),
                Some("Error: Core was settled without merging")
            );
            assert!(mark.bounds().right() <= window.find("tree-progress").bounds().left());
            slot.borrow().as_ref().unwrap().update(cx, |host, cx| {
                host.1.dispatched_at = Some(1);
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("spec-input-tree-waiting").is_none());
        })
        .unwrap();
    }

    struct SpecHost(Entity<Project>, Module);
    impl Render for SpecHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |project, cx| {
                project.plan_spec(&self.1, 0, false, None, window, cx)
            })
        }
    }

    #[gpui_kit::test]
    fn spec_row_accessibility_names_the_spec(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut node = module("core-review", Some("module-core"));
        node.title = "Review".into();
        node.kind = Some("submodule-design".into());
        node.status = Some("draft".into());
        node.path = Some("src/daemon/review/SPEC.md".into());
        let window = cx.open_window(size(px(500.), px(160.)), |window, cx| {
            let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            let host = cx.new(|_| SpecHost(project, node));
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("plan-spec-core-review").label(), Some("Review"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn memory_badge_opens_project_settings_without_selecting_the_spec(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
            cx.update_global::<crate::workbench::Workbench, _>(|state, _| {
                state.project_name = Some("Fixture".into());
            });
        });
        let mut project = None;
        let window = cx.open_window(size(px(400.), px(300.)), |window, cx| {
            let view = cx.new(|cx| {
                let view = Project::new(endpoint, None, None, window, cx);
                view.memory.update(cx, |memory, cx| {
                    memory.replace(
                        (0..3)
                            .map(|index| crate::memory_model::Note {
                                id: format!("mfixture{index}"),
                                scope: "project".into(),
                                kind: "convention".into(),
                                area: "core".into(),
                                title: "A note".into(),
                                body: String::new(),
                                author: "user".into(),
                                status: "active".into(),
                                created: 1,
                                updated: 1,
                            })
                            .collect(),
                        cx,
                    );
                });
                view
            });
            project = Some(view.clone());
            let host = cx.new(|_| SpecHost(view, module("core", None)));
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("spec-memory-core").label(),
                Some("3 memory notes")
            );
            window.click("spec-memory-core", cx);
            assert!(project.read(cx).spec_tabs.is_empty());
        })
        .unwrap();
        cx.run_until_parked();
        let settings = cx.read(|cx| {
            cx.windows()
                .into_iter()
                .find(|handle| handle.window_id() != window.window_id())
                .expect("Memory badge opens Settings")
        });
        cx.update_window(settings, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("Memory").selected(), Some(true));
            assert_eq!(window.find("settings-all-projects").selected(), Some(false));
            assert_eq!(window.find("settings-project-name").selected(), Some(true));
        })
        .unwrap();
    }

    struct NamesHost(Entity<Project>);

    impl Render for NamesHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(view.title_bar(cx))
                    .child(view.specs(window, cx))
                    .child(view.merges(cx))
            })
        }
    }

    #[gpui_kit::test]
    fn spec_activity_survives_disclosures_and_clears_when_only_settled_or_idle_work_remains(
        cx: &mut TestAppContext,
    ) {
        use crate::workspace_status::{ColourRole, WorkspaceStatus};
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(500.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let modules = [
                    ("goal", None, "goal-and-requirements"),
                    ("architecture", Some("goal"), "architecture-design"),
                    ("Core", Some("architecture"), "module-design"),
                    ("Board", Some("Core"), "submodule-design"),
                    ("leaf", Some("Board"), "task-spec"),
                    ("Empty", Some("Core"), "submodule-design"),
                ]
                .map(|(id, parent, kind)| {
                    let mut node = module(id, parent);
                    node.kind = Some(kind.into());
                    node.status = Some("draft".into());
                    view.spec_expansion.select(id);
                    node
                });
                let tasks = [("busy", "working"), ("attention", "waiting")].map(|(id, key)| {
                    let mut task = task(id, "leaf");
                    task.status = "done".into();
                    task.workspace_status = WorkspaceStatus::new(key);
                    task
                });
                view.state = Some(state(modules.into(), tasks.into()));
                view
            });
            project = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                NamesHost(view)
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["goal", "architecture", "Core", "Board", "leaf"] {
                let row = window.within(SharedString::from(format!("spec-row-{id}")));
                let dot = SharedString::from(format!("spec-activity-{id}"));
                assert_eq!(row.find_all(dot.clone()).len(), 1);
                assert_eq!(row.find(dot).label(), Some("Needs you"));
                assert!(
                    row.find(SharedString::from(format!("spec-status-{id}")))
                        .visible()
                );
                assert_eq!(
                    window
                        .find(SharedString::from(format!("spec-row-{id}")))
                        .bounds()
                        .size
                        .height,
                    px(ROW)
                );
            }
            assert!(window.try_find("spec-activity-Empty").is_none());
            for id in ["Core", "Board"] {
                window.click(SharedString::from(format!("spec-disclosure-{id}")), cx);
                assert_eq!(
                    window
                        .find(SharedString::from(format!("spec-activity-{id}")))
                        .label(),
                    Some("Needs you")
                );
                assert!(window.try_find("plan-task-busy").is_none());
                window.click(SharedString::from(format!("spec-disclosure-{id}")), cx);
                assert!(window.find("plan-task-busy").visible());
            }
        })
        .unwrap();
        project.update(cx, |view, cx| {
            let tasks = &mut view.state.as_mut().unwrap().tasks;
            tasks[1].settled = true;
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("spec-activity-Core").label(),
                Some("In progress")
            );
            let state = project.read(cx).state.as_ref().unwrap();
            assert_eq!(
                spec_tree::spec_activities(state)["Core"].colour(),
                ColourRole::Accent
            );
        })
        .unwrap();
        for _ in 0..45 {
            cx.run_until_parked();
            cx.executor()
                .advance_clock(std::time::Duration::from_nanos(1_000_000_000 / 15));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                let alphas = busy_pulse::drawn_opacities(window, cx);
                assert_eq!(alphas.len(), 6, "task and all five ancestor dots breathe");
                assert!(
                    alphas.iter().all(|alpha| (alpha - alphas[0]).abs() < 0.001),
                    "{alphas:?}"
                );
            })
            .unwrap();
        }
        project.update(cx, |view, cx| {
            view.state.as_mut().unwrap().tasks[0].workspace_status = WorkspaceStatus::new("idle");
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["goal", "architecture", "Core", "Board", "leaf", "Empty"] {
                assert!(
                    window
                        .try_find(SharedString::from(format!("spec-activity-{id}")))
                        .is_none()
                );
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn only_tasks_render_counts(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let window = cx.open_window(size(px(500.), px(500.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let modules = [
                    ("goal", None, "goal-and-requirements"),
                    ("architecture", Some("goal"), "architecture-design"),
                    ("App", Some("architecture"), "module-design"),
                    ("Settings", Some("App"), "submodule-design"),
                    ("Empty", Some("App"), "submodule-design"),
                ]
                .map(|(id, parent, kind)| {
                    let mut node = module(id, parent);
                    node.kind = Some(kind.into());
                    view.spec_expansion.select(id);
                    node
                });
                let mut task = task("settings-task", "Settings");
                task.progress = daemon::Progress {
                    done: 999,
                    total: 999,
                    ..Default::default()
                };
                let mut app_task = task.clone();
                app_task.id = "app-task".into();
                app_task.module = "App".into();
                app_task.progress = daemon::Progress {
                    done: 1,
                    total: 2,
                    ..Default::default()
                };
                view.state = Some(state(modules.into(), vec![task, app_task]));
                view
            });
            let host = cx.new(|cx| {
                cx.observe(&project, |_, _, cx| cx.notify()).detach();
                NamesHost(project)
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["goal", "architecture", "App", "Settings", "Empty"] {
                let id = SharedString::from(format!("plan-spec-{id}"));
                assert!(
                    !window
                        .find(id.clone())
                        .label()
                        .unwrap()
                        .contains("steps complete")
                );
                assert!(window.within(id).try_find("tree-progress").is_none());
            }
            assert!(
                window.try_find("spec-disclosure-Settings").is_some(),
                "task children retain the spec disclosure"
            );
            assert!(window.try_find("spec-disclosure-Empty").is_none());
            let app_count = window.within("plan-task-app-task").find("tree-progress");
            let task_count = window
                .within("plan-task-settings-task")
                .find("tree-progress");
            assert_eq!(
                app_count.label(),
                Some("1 of 2 steps complete (50 percent)")
            );
            assert_eq!(
                task_count.label(),
                Some("999 of 999 steps complete (100 percent)")
            );
            assert_eq!(app_count.bounds().right(), task_count.bounds().right());
            for (count, text) in [(&app_count, "1/2"), (&task_count, "999/999")] {
                let line = window.text_system().shape_line(
                    text.into(),
                    px(DETAIL_TEXT),
                    &[window.text_style().to_run(text.len())],
                    None,
                );
                let width = count.bounds().size.width;
                assert!(
                    width >= line.width && width < line.width + px(1.),
                    "{text} is only as wide as its text: {width:?} for {:?}",
                    line.width
                );
                assert!(count.bounds().size.height < px(DETAIL_TEXT * 2.));
            }
            window.click("spec-disclosure-App", cx);
            assert!(
                window
                    .within("plan-spec-App")
                    .try_find("tree-progress")
                    .is_none()
            );
            assert!(window.try_find("plan-spec-Settings").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn task_names_keep_full_titles_accessible_across_panels(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(800.), px(800.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(
                    Endpoint::parse("http://127.0.0.1:9").unwrap(),
                    None,
                    None,
                    window,
                    cx,
                );
                let tasks = [
                    ("label", Some("Login fix"), Some("treadle/login-retry")),
                    ("branch", None, Some("treadle/retry-branch")),
                    ("title", None, None),
                ]
                .map(|(id, label, branch)| TaskInfo {
                    id: id.into(),
                    title: format!("Full task title for {id}"),
                    label: label.map(str::to_owned),
                    branch: branch.map(str::to_owned),
                    phase: if id == "branch" {
                        "awaiting_you"
                    } else {
                        "plan_pending"
                    }
                    .into(),
                    workspace_status: crate::workspace_status::WorkspaceStatus::new(
                        if id == "branch" {
                            "awaiting_you"
                        } else {
                            "plan_pending"
                        },
                    ),
                    steps: vec![daemon::Step {
                        id: "1".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
                .to_vec();
                view.state = Some(state(vec![], tasks));
                view.spec_expansion.select(UNASSIGNED);
                view.selected = "label".into();
                view
            });
            project = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                NamesHost(view)
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        for (id, short) in [
            ("label", "Login fix"),
            ("branch", "retry-branch"),
            ("title", "Full task title for title"),
        ] {
            project.update(cx, |view, cx| {
                view.selected = id.into();
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(
                    window
                        .try_find(SharedString::from(format!("pending-decision-{id}")))
                        .is_none()
                );
                let first = window.find("unassigned-label");
                assert_eq!(
                    first.bounds().top(),
                    window.find("specs-view-switch").bounds().bottom() + px(SPACE_1 * 2.)
                );
                if id != "branch" {
                    assert!(
                        window
                            .try_find(SharedString::from(format!("approve-plan-{id}")))
                            .is_none()
                    );
                    assert!(
                        window
                            .find(SharedString::from(format!("send-back-plan-{id}")))
                            .visible()
                    );
                }
                let title = format!("Full task title for {id}");
                assert_eq!(window.find("workspace-title").label(), Some(title.as_str()));
                for prefix in ["plan-task", "merge-row"] {
                    let row = window.find(SharedString::from(format!("{prefix}-{id}")));
                    assert!(row.label().unwrap().contains(&title), "{prefix}");
                }
                let task = project
                    .read(cx)
                    .state
                    .as_ref()
                    .unwrap()
                    .workspace(id)
                    .unwrap();
                assert_eq!(workspaces::workspace_name(task), short);
                assert_eq!(
                    workspace_tooltip(task, Activity::Quiet),
                    format!("{short} ({id})")
                );
            })
            .unwrap();
        }
        for key in [
            "starting",
            "setting_up",
            "working",
            "reviewing",
            "checking",
            "merging",
            "waiting",
            "stuck",
            "done",
            "idle",
            "draft",
        ] {
            let status = crate::workspace_status::WorkspaceStatus::new(key);
            let hint = status.short_name().to_owned();
            project.update(cx, |view, cx| {
                for task in &mut view.state.as_mut().unwrap().tasks {
                    task.workspace_status = status.clone();
                }
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("pending-decision-label").is_none());
                let row = window.within("plan-task-label");
                assert!(row.find("status-mark").visible());
                assert_eq!(
                    row.find("workspace-status-glyph").label(),
                    Some(hint.as_str())
                );
                assert!(row.try_find("activity-badge").is_none());
                if status.glyph().is_empty() {
                    let badge = window.within("merge-row-label").find("activity-badge");
                    assert!(badge.visible());
                    assert_eq!(badge.label(), Some(hint.as_str()));
                }
            })
            .unwrap();
        }
    }

    #[test]
    fn daemon_status_drives_marks_ink_labels_and_sidebar_hints_for_every_key() {
        for definition in crate::workspace_status::DEFINITIONS {
            let mut task = task("t1", "");
            task.title = "Status example".into();
            task.status = "done".into();
            task.phase = "done".into();
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new(definition.key);
            assert_eq!(glyph(&task.workspace_status.key), definition.glyph);
            assert_eq!(
                status_color(&task.workspace_status.key),
                task.workspace_status.color()
            );
            assert_eq!(task.workspace_status.key, definition.key);
            assert_eq!(
                workspace_tooltip(&task, Activity::Quiet),
                "Status example (t1)"
            );
            assert!(workspace_description(&task).contains(task.workspace_status.short_name()));
            assert_eq!(task.workspace_status.name, definition.name);
            assert_eq!(task.workspace_status.detail, definition.meaning);
            assert_eq!(task.workspace_status.colour, definition.colour);
        }
    }

    #[test]
    fn plan_uses_parent_ancestry_and_keeps_unassigned_tasks() {
        let state = state(
            vec![module("child", Some("parent")), module("parent", None)],
            vec![
                task("nested", "child"),
                task("direct", "parent"),
                task("unassigned", "unknown"),
            ],
        );
        let rows = plan_rows(&state);
        let rows = rows
            .iter()
            .map(|row| match row {
                PlanRow::Module(module, depth) => ("module", module.id.as_str(), *depth),
                PlanRow::Task(task, depth) => ("task", task.id.as_str(), *depth),
                PlanRow::Unassigned(depth) => ("group", "Unassigned", *depth),
                PlanRow::Settled { .. } => unreachable!(),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("module", "parent", 0),
                ("module", "child", 1),
                ("task", "nested", 2),
                ("task", "direct", 1),
                ("group", "Unassigned", 0),
                ("task", "unassigned", 1)
            ]
        );
    }

    #[test]
    fn cyclic_or_missing_module_parents_do_not_hide_or_duplicate_work() {
        let state = state(
            vec![
                module("a", Some("b")),
                module("b", Some("a")),
                module("orphan", Some("missing")),
            ],
            vec![task("t1", "a"), task("t2", "b")],
        );
        let rows = plan_rows(&state);
        assert_eq!(rows.len(), 5);
        let modules = rows
            .iter()
            .filter_map(|row| match row {
                PlanRow::Module(module, _) => Some(module.id.as_str()),
                _ => None,
            })
            .collect::<HashSet<_>>();
        assert_eq!(modules.len(), 3);
    }

    #[test]
    fn empty_progress_and_overcomplete_progress_have_bounded_bars() {
        assert_eq!(daemon::Progress::default().percentage(), 0.);
        assert_eq!(daemon::Progress { done: 3, total: 2 }.percentage(), 100.);
        assert_eq!(daemon::Progress { done: 1, total: 4 }.percentage(), 25.);
    }

    #[test]
    fn collapsed_modules_remove_all_descendants_but_leave_sibling_tasks_actionable() {
        let state = state(
            vec![
                module("parent", None),
                module("child", Some("parent")),
                module("sibling", None),
            ],
            vec![
                task("direct", "parent"),
                task("nested", "child"),
                task("visible", "sibling"),
            ],
        );
        let collapsed = HashSet::from(["parent".into()]);
        let rows = visible_plan_rows(&state, &collapsed);
        let ids = rows
            .iter()
            .map(|row| match row {
                PlanRow::Module(module, _) => module.id.as_str(),
                PlanRow::Task(task, _) => task.id.as_str(),
                PlanRow::Unassigned(_) => "Unassigned",
                PlanRow::Settled { .. } => "Settled",
            })
            .collect::<Vec<_>>();
        assert_eq!(ids, ["parent", "sibling", "visible"]);
        assert_eq!(visible_plan_rows(&state, &HashSet::new()).len(), 6);
    }

    #[test]
    fn every_status_has_legible_ink_against_the_panel() {
        for status in [
            "draft",
            "idle",
            "working",
            "starting",
            "waiting",
            "stuck",
            "hibernated",
            "done",
            "exited",
        ] {
            let ratio = gpui_cn::theme::contrast_ratio(
                gpui_kit::rgb(status_color(status)).into(),
                gpui_kit::rgb(crate::theme::PANEL).into(),
            );
            assert!(ratio >= 4.5, "{status} contrast is {ratio}");
        }
    }

    #[test]
    fn step_glyphs_use_step_state_and_only_working_tasks_accent_in_progress() {
        for task in ["working", "idle", "waiting", "done"] {
            assert_eq!(step_appearance("pending", task), ("○", MUTED));
            assert_eq!(step_appearance("done", task), ("✓", GREEN));
        }
        for task in ["idle", "waiting", "starting", "draft"] {
            assert_eq!(step_appearance("in_progress", task), ("○", MUTED));
            assert_eq!(step_appearance("started", task), ("○", MUTED));
        }
        assert_eq!(step_appearance("in_progress", "working"), ("●", ACCENT));
        assert_eq!(step_appearance("started", "working"), ("●", ACCENT));
    }
}
