use super::*;
use crate::panel_widths::Side;

#[derive(Clone)]
struct PanelDrag {
    project: EntityId,
    side: Side,
    grab: Rc<Cell<Pixels>>,
}
impl Render for PanelDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Project {
    pub(super) fn side_divider(
        &self,
        side: Side,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let projects = side == Side::Projects;
        let (width, other) = if projects {
            self.live_panel_widths
        } else {
            (self.live_panel_widths.1, self.live_panel_widths.0)
        };
        let left = if projects {
            px(width - 3.)
        } else {
            viewport.width - px(width + 3.)
        };
        let minimum = self
            .panes
            .tree
            .minimum((
                self.pane_minimum.width.into(),
                self.pane_minimum.height.into(),
            ))
            .0;
        let drag = PanelDrag {
            project: cx.entity_id(),
            side,
            grab: Rc::new(Cell::new(px(3.))),
        };
        deferred(
            div()
                .id(if projects {
                    "projects-divider"
                } else {
                    "inspector-divider"
                })
                .absolute()
                .left(left)
                .top(px(TITLE_HEIGHT))
                .bottom(px(STATUS_HEIGHT))
                .w(px(6.))
                .cursor(CursorStyle::ResizeLeftRight)
                .role(Role::Splitter)
                .aria_label(if projects {
                    "Resize Projects"
                } else {
                    "Resize right panel"
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                        if event.click_count == 2 {
                            view.panel_widths.reset(side);
                            cx.notify();
                        }
                    }),
                )
                .on_drag(drag, |drag, position, _, cx| {
                    drag.grab.set(position.x);
                    cx.new(|_| drag.clone())
                })
                .on_drag_move(
                    cx.listener(move |view, event: &DragMoveEvent<PanelDrag>, _, cx| {
                        let drag = event.drag(cx);
                        if drag.project != cx.entity_id() || drag.side != side {
                            return;
                        }
                        let delta = f32::from(
                            event.event.position.x - event.bounds.origin.x - drag.grab.get(),
                        );
                        let before = view.panel_widths;
                        view.panel_widths.resize(
                            side,
                            width + if projects { delta } else { -delta },
                            viewport.width.into(),
                            other,
                            minimum,
                        );
                        if view.panel_widths != before {
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(if projects { 2. } else { 3. }))
                        .top_0()
                        .bottom_0()
                        .w(px(1.))
                        .bg(rgb(BORDER)),
                ),
        )
        .with_priority(20)
        .into_any_element()
    }
}
