use super::spec_graph::{self, NodeState};
use super::*;
use crate::short_text::{Limit, clip};
use gpui_kit::base::ElementExt as _;

const NODE_WIDTH: f32 = ROW * 6.;
const NODE_HEIGHT: f32 = ROW + SPACE_2;
const COLUMN_GAP: f32 = SPACE_3 * 4.;
const ROW_GAP: f32 = SPACE_3 * 2.;

impl Project {
    pub(super) fn specs_graph(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = &self.state else {
            if self.awaiting_server() {
                return super::skeleton::pane("spec-graph-loading", cx).into_any_element();
            }
            return div().into_any_element();
        };
        let graph = spec_graph::project(state);
        if graph.nodes.is_empty() {
            return empty("No specs have inputs.")
                .id("spec-graph-empty")
                .test_support()
                .role(Role::Label)
                .aria_label("No specs have inputs.")
                .into_any_element();
        }
        let scroll = window
            .use_keyed_state(
                SharedString::from(format!("spec-graph-scroll-state:{}", state.repo)),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        let mut focus_positions = Vec::new();
        let previous_focus = window
            .use_keyed_state(
                SharedString::from(format!("spec-graph-reveal:{}", state.repo)),
                cx,
                |_, _| Rc::new(Cell::new(None)),
            )
            .read(cx)
            .clone();
        let mut rows = HashMap::<usize, usize>::new();
        let positions: HashMap<_, _> = graph
            .nodes
            .iter()
            .map(|node| {
                let row = rows.entry(node.depth).or_default();
                let position = point(
                    px(SPACE_3 + node.depth as f32 * (NODE_WIDTH + COLUMN_GAP)),
                    px(SPACE_3 * 3. + *row as f32 * (NODE_HEIGHT + ROW_GAP)),
                );
                *row += 1;
                (node.task.id.as_str(), position)
            })
            .collect();
        let width = SPACE_3 * 2.
            + rows.keys().max().copied().unwrap_or(0) as f32 * (NODE_WIDTH + COLUMN_GAP)
            + NODE_WIDTH;
        let height = SPACE_3 * 4.
            + rows.values().max().copied().unwrap_or(1) as f32 * (NODE_HEIGHT + ROW_GAP);
        let edges: Vec<_> = graph
            .edges
            .iter()
            .map(|(input, dependent)| (positions[input], positions[dependent]))
            .collect();
        let mut content = div()
            .id("spec-graph-content")
            .test_support()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        for (from, to) in &edges {
                            let start =
                                bounds.origin + *from + point(px(NODE_WIDTH), px(NODE_HEIGHT / 2.));
                            let end = bounds.origin + *to + point(px(0.), px(NODE_HEIGHT / 2.));
                            let mut path = PathBuilder::stroke(px(1.));
                            path.move_to(start);
                            if to.x - from.x > px(NODE_WIDTH + COLUMN_GAP + SPACE_1) {
                                let lane = bounds.origin.y + px(SPACE_3);
                                path.line_to(start + point(px(SPACE_2), px(0.)));
                                path.line_to(point(start.x + px(SPACE_2), lane));
                                path.line_to(point(end.x - px(SPACE_2), lane));
                                path.line_to(end - point(px(SPACE_2), px(0.)));
                                path.line_to(end);
                            } else {
                                let middle = (start.x + end.x) / 2.;
                                path.cubic_bezier_to(
                                    end,
                                    point(middle, start.y),
                                    point(middle, end.y),
                                );
                            }
                            path.move_to(end - point(px(SPACE_1), px(SPACE_1)));
                            path.line_to(end);
                            path.line_to(end - point(px(SPACE_1), px(-SPACE_1)));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgb(MUTED));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        for node in &graph.nodes {
            let task = node.task;
            let position = positions[task.id.as_str()];
            let name = clip(&workspaces::workspace_name(task), Limit::Row);
            let status = spec_graph::node_state(task);
            let (label, hint) = match status {
                NodeState::Landed => ("Landed".to_owned(), "Landed".to_owned()),
                NodeState::Running => ("Running".to_owned(), "Running".to_owned()),
                NodeState::NeedsYou => ("Needs you".to_owned(), "Needs you".to_owned()),
                NodeState::Waiting(_) => ("Waiting".to_owned(), task.input_state.hint().unwrap()),
                NodeState::Blocked(reason) => ("Blocked".to_owned(), clip(reason, Limit::Tooltip)),
                NodeState::Draft => ("Draft".to_owned(), "Draft".to_owned()),
                NodeState::Other => (
                    task.workspace_status.name.clone(),
                    task.workspace_status.name.clone(),
                ),
            };
            let mark = match status {
                NodeState::Landed => icon(IconName::GitMerge)
                    .text_color(rgb(MUTED))
                    .into_any_element(),
                NodeState::Running => {
                    spec_status_mark(format!("graph-pulse-{}", task.id), "●", ACCENT, window, cx)
                        .into_any_element()
                }
                NodeState::NeedsYou => status_mark("●", AMBER).into_any_element(),
                NodeState::Waiting(_) | NodeState::Blocked(_) => {
                    input_mark(task, "graph", window, cx).unwrap()
                }
                _ => spec_task_status(task, window, cx).into_any_element(),
            };
            let id = task.id.clone();
            let focus = window
                .use_keyed_state(
                    SharedString::from(format!("spec-graph-focus:{}:{id}", state.repo)),
                    cx,
                    |_, cx| cx.focus_handle().tab_stop(true),
                )
                .read(cx)
                .clone();
            focus_positions.push((focus.clone(), position));
            let selected = spec_tree::selected_task(&self.selected, self.tabs.get(&self.selected))
                == Some(id.as_str());
            content = content.child(
                TreeButton::new(SharedString::from(format!("spec-graph-node-{id}")))
                    .track_focus(&focus)
                    .accessibility_label(format!("{name}, {label}"))
                    .absolute()
                    .left(position.x)
                    .top(position.y)
                    .w(px(NODE_WIDTH))
                    .h(px(NODE_HEIGHT))
                    .px(px(SPACE_2))
                    .py_0()
                    .gap(px(SPACE_2))
                    .justify_start()
                    .rounded(px(ROW_RADIUS))
                    .border_1()
                    .border_color(rgb(if selected { ACCENT } else { BORDER }))
                    .bg(rgb(if selected { SELECTED } else { PANEL }))
                    .text_size(px(SMALL_TEXT))
                    .font_normal()
                    .text_color(rgb(TEXT))
                    .hover(|style| style.bg(rgb(HOVER)))
                    .focus_visible(|style| style.border_color(rgb(ACCENT)))
                    .when(task.status == "draft", |node| node.text_color(rgb(MUTED)))
                    .child(mark)
                    .child(truncated(name))
                    .managed_tooltip(hint, window, cx)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        dismiss_tooltips(window, cx);
                        view.open_workspace_for_need(&id, window, cx);
                    })),
            );
        }
        let reveal = scroll.clone();
        div()
            .id("spec-input-graph")
            .test_support()
            .role(Role::Group)
            .aria_label("Spec dependencies")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .relative()
            .overflow_hidden()
            .on_prepaint(move |_, window, _| {
                let focused = focus_positions
                    .iter()
                    .position(|(focus, _)| focus.is_focused(window));
                if previous_focus.replace(focused) == focused {
                    return;
                }
                if let Some(index) = focused {
                    let position = focus_positions[index].1;
                    let visible = reveal.bounds().size;
                    let offset = reveal.offset();
                    let axis = |start: Pixels,
                                length: f32,
                                offset: Pixels,
                                extent: Pixels,
                                max: Pixels| {
                        let next = if start + offset < px(SPACE_2) {
                            px(SPACE_2) - start
                        } else if start + offset + px(length + SPACE_2) > extent {
                            extent - start - px(length + SPACE_2)
                        } else {
                            offset
                        };
                        next.clamp(-max, px(0.))
                    };
                    let max = reveal.max_offset();
                    let next = point(
                        axis(position.x, NODE_WIDTH, offset.x, visible.width, max.x),
                        axis(position.y, NODE_HEIGHT, offset.y, visible.height, max.y),
                    );
                    if next != offset {
                        reveal.set_offset(next);
                        window.request_animation_frame();
                    }
                }
            })
            .child(
                div()
                    .id("spec-graph-scroll")
                    .test_support()
                    .track_scroll(&scroll)
                    .absolute()
                    .size_full()
                    .overflow_scroll()
                    .child(content),
            )
            .child(gpui_kit::base::Scrollbar::horizontal(&scroll).id("spec-graph-horizontal"))
            .child(gpui_kit::base::Scrollbar::vertical(&scroll).id("spec-graph-vertical"))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{base::Root, test::TestWindowExt as _};

    #[gpui_kit::test]
    fn graph_switch_nodes_keyboard_order_and_selection_share_tree_behavior(
        cx: &mut TestAppContext,
    ) {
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
        let window = cx.open_window(size(px(1200.), px(700.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut project = Project::new(endpoint, None, None, window, cx);
                let tasks = [("last", vec!["first"], 3), ("first", vec![], 0)]
                    .map(|(id, inputs, count)| TaskInfo {
                        id: id.into(),
                        title: id.into(),
                        module: "core".into(),
                        spec_file: Some(format!(".treadle/tasks/{id}.md")),
                        input_task_ids: inputs.into_iter().map(str::to_owned).collect(),
                        status: "draft".into(),
                        steps: (0..count).map(|_| daemon::Step::default()).collect(),
                        ..Default::default()
                    })
                    .to_vec();
                project.state = Some(crate::ui::test_support::state(
                    vec![crate::ui::test_support::module("core", None)],
                    tasks,
                ));
                project.specs_open = true;
                project
            });
            *saved.borrow_mut() = Some(project.clone());
            Root::new(project, window, cx)
        });
        let project = slot.borrow().as_ref().unwrap().clone();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("spec-input-graph").is_none());
            window.click("specs-view-graph", cx);
            window.render_frame(cx);
            assert!(project.read(cx).spec_expansion.graph());
            assert_eq!(
                window.find("spec-graph-node-first").label(),
                Some("first, Draft")
            );
            assert_eq!(
                window.find("spec-graph-node-last").label(),
                Some("last, Draft")
            );
            assert!(
                window.find("spec-graph-node-first").bounds().left()
                    < window.find("spec-graph-node-last").bounds().left()
            );
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(window.find("spec-graph-node-first").focused(), Some(true));
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(window.find("spec-graph-node-last").focused(), Some(true));
            window.render_frame(cx);
            assert!(
                window.find("spec-graph-node-last").bounds().right()
                    <= window.find("spec-input-graph").bounds().right()
            );
            window.press("enter", cx);
            window.render_frame(cx);
            assert_eq!(project.read(cx).selected, "last");
            assert_eq!(
                project.read(cx).panes.active().unwrap().id,
                "task-spec:last"
            );
            window.click("spec-graph-node-first", cx);
            window.render_frame(cx);
            assert_eq!(project.read(cx).selected, "first");
            assert_eq!(
                project.read(cx).panes.active().unwrap().id,
                "task-spec:first"
            );
            window.scroll(
                "spec-graph-scroll",
                ScrollDelta::Pixels(point(px(200.), px(0.))),
                cx,
            );
            window.render_frame(cx);
            let left = window.find("spec-graph-node-first").bounds().left();
            window.scroll(
                "spec-graph-scroll",
                ScrollDelta::Pixels(point(px(-200.), px(0.))),
                cx,
            );
            window.render_frame(cx);
            assert!(window.find("spec-graph-node-first").bounds().left() < left);
            window.scroll(
                "spec-graph-scroll",
                ScrollDelta::Pixels(point(px(200.), px(0.))),
                cx,
            );
            window.render_frame(cx);
            assert_eq!(window.find("spec-graph-node-first").bounds().left(), left);
            project.update(cx, |view, cx| {
                let root = view.state.as_ref().unwrap().tasks[1].clone();
                view.state.as_mut().unwrap().tasks = std::iter::once(root.clone())
                    .chain((0..40).map(|index| TaskInfo {
                        id: format!("leaf-{index}"),
                        title: format!("Leaf {index}"),
                        input_task_ids: vec![root.id.clone()],
                        ..root.clone()
                    }))
                    .collect();
                cx.notify();
            });
            window.render_frame(cx);
            let top = window.find("spec-graph-node-leaf-0").bounds().top();
            window.scroll(
                "spec-graph-scroll",
                ScrollDelta::Pixels(point(px(0.), px(-300.))),
                cx,
            );
            window.render_frame(cx);
            assert!(window.find("spec-graph-node-leaf-0").bounds().top() < top);
            window.scroll(
                "spec-graph-scroll",
                ScrollDelta::Pixels(point(px(0.), px(300.))),
                cx,
            );
            window.render_frame(cx);
            assert_eq!(window.find("spec-graph-node-leaf-0").bounds().top(), top);
            window.click("specs-view-tree", cx);
            window.render_frame(cx);
            assert!(!project.read(cx).spec_expansion.graph());
            assert!(window.try_find("spec-input-graph").is_none());
            project.update(cx, |view, cx| {
                view.state.as_mut().unwrap().tasks.clear();
                view.spec_expansion.set_graph(true);
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("spec-graph-empty").label(),
                Some("No specs have inputs.")
            );
        })
        .unwrap();
    }
}
