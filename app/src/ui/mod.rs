//! Treadle workspaces, persistent terminals and the plan / changes inspector.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_cn::terminal::{Engine, EngineOptions, StreamSource, TerminalEvent, TerminalState};
use gpui_cn::{
    Button, ContextMenu, DropdownMenu, Icon, MenuEntry, MenuEvent, MenuState, ScrollArea, TitleBar,
    TooltipExt as _, TooltipTrigger,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, Placement, Selectable as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::daemon::{self, Diff, DiffFile, Endpoint, Module, State, TaskInfo};

use crate::plan_expansion::PlanExpansion;
use crate::terminal_pane::Session;
use crate::theme::*;
use crate::tree_row::{TreeButton, trailing, tree_container, tree_row};
use crate::workspace_form::{FormEvent, WorkspaceForm};
use crate::workspace_tabs::{Kind as TabKind, WorkspaceTabs};
use crate::workspaces::{Activity, ActivityHistory, BadgeRow};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectorTab {
    Specs,
    Files,
    Merge,
}

#[path = "specs/changes_panel.rs"]
mod changes_panel;
mod commands;
mod daemon_update;
mod plan_actions;
mod plan_review;
// Multi-agent workspace presentation stays separate from window chrome.
mod empty_workspace;
mod file_tabs;
mod diff_tab;
mod files_panel;
mod glance;
pub(crate) mod kit;
pub(crate) mod memory_panel;
mod merge_panel;
mod pane_ui;
mod panel_resize;
mod port_chips;
mod project;
mod project_actions;
mod project_empty;
mod project_window;
mod run_controls;
mod sidebar;
mod skeleton;
#[path = "specs/spec_preview.rs"]
mod spec_preview;
#[path = "specs/spec_tree.rs"]
mod spec_tree;
#[path = "specs/specs_panel.rs"]
mod specs_panel;
mod status_bar;
pub(crate) mod status_marks;
mod tab_menu;
mod terminal_panel;
mod title_bar;
mod window_chrome;
mod workspace_ui;

pub use project_window::Attach;
use sidebar::{
    SidebarActivity, WorkspaceGroups, workspace_description, workspace_name, workspace_tooltip,
};
use workspace_ui::WorkspaceUi;

actions!(
    workbench,
    [
        NewShell,
        CloseTab,
        OpenProject,
        SplitRight,
        SplitDown,
        PaneLeft,
        PaneRight,
        PaneUp,
        PaneDown,
        PreviousTab,
        NextTab
    ]
);

pub struct Project {
    path: Option<std::path::PathBuf>,
    managed: bool,
    presented: bool,
    connection: crate::workbench::Connection,
    daemon_update: daemon_update::Notice,
    panels: Entity<crate::monitor::Panels>,
    restore_tab: Option<String>,
    workspace_ui: WorkspaceUi,
    endpoint: Endpoint,
    grid: Option<usize>,
    state: Option<State>,
    workspace_groups: WorkspaceGroups,
    sidebar_activity: SidebarActivity,
    tree_activity: ActivityHistory,
    sidebar_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    terminals: HashMap<String, Session>,
    files: HashMap<String, Entity<crate::file_viewer::Viewer>>,
    diff_tabs: HashMap<String, Entity<diff_tab::DiffTab>>,
    plan_reviews: HashMap<String, plan_review::Review>,
    spec_tabs: HashMap<String, Entity<spec_preview::SpecTab>>,
    memory: Entity<memory_panel::Memory>,
    memory_notes: HashMap<String, Entity<memory_panel::NoteView>>,
    last_open_file: u64,
    files_tree: Entity<files_panel::Browser>,
    inspector_tab: InspectorTab,
    inspector_focus: FocusHandle,
    merge_report: Entity<crate::workspace_report::ReportView>,
    merge_selected: Option<String>,
    terminal_settings: crate::terminal_colors::TerminalSettings,
    _terminal_poll: gpui_kit::Task<()>,
    selected: String,
    error: Option<String>,
    project_open: bool,
    projects_open: bool,
    specs_open: bool,
    changes_open: bool,
    diff_tree: bool,
    changes_conflicts_only: bool,
    spec_expansion: PlanExpansion,
    task_expansion: PlanExpansion,
    collapsed_directories: HashSet<String>,
    diff: Option<Diff>,
    diff_generation: u64,
    diff_error: Option<String>,
    changes_reveal: Option<String>,
    changes_list: ListState,
    changes_rows: Rc<Vec<changes_panel::ChangesRow>>,
    changes_cache: changes_panel::ChangesCache,
    diff_selection: Option<Sender<String>>,
    tabs: HashMap<String, WorkspaceTabs>,
    tab_scroll: HashMap<String, ScrollHandle>,
    panes: crate::panes::Layout,
    pane_menus:
        HashMap<crate::panes::PaneId, (Entity<MenuState>, Entity<MenuState>, Entity<MenuState>)>,
    run_pending: HashSet<String>,
    sidebar_shell_menus: HashMap<String, Entity<MenuState>>,
    shell_visibility: HashSet<String>,
    tab_context_menus: HashMap<String, Entity<MenuState>>,
    drop_zone: Option<(crate::panes::PaneId, crate::panes::Zone)>,
    bulk_close: Option<tab_menu::BulkCloseWarning>,
    rename_shell: Option<tab_menu::RenameShell>,
    plan_dialog: Option<plan_actions::PlanDialog>,
    pane_area: Size<Pixels>,
    pane_minimum: Size<Pixels>,
    panel_widths: crate::panel_widths::PanelWidths,
    live_panel_widths: (f32, f32),
    pending_agent_panes: HashMap<String, crate::panes::PaneId>,
    workspace_menus: HashMap<String, Entity<MenuState>>,
    workspace_agent_menus: HashMap<String, Entity<MenuState>>,
    spec_task_menus: HashMap<String, Entity<MenuState>>,
    overlap_menus: HashMap<String, Entity<MenuState>>,
    project_menu: Entity<MenuState>,
    project_actions_menu: Entity<MenuState>,
    project_focus: FocusHandle,
    tab_menu: Entity<MenuState>,
    workspace_form: Entity<WorkspaceForm>,
    form_anchor: Option<&'static str>,
    form_generation: u64,
    pending_workspace: Option<String>,
    pending_notification: Option<String>,
    command_error: Option<String>,
    pending_shells: HashSet<String>,
    tab_focus: FocusHandle,
    empty_focus: FocusHandle,
    empty_agent_focus: FocusHandle,
    project_scroll: PanelScroll,
    specs_scroll: PanelScroll,
    icon_tooltips: Rc<RefCell<IconTooltips>>,
    _poll: Task<()>,
    _diff_poll: Option<Task<()>>,
    _sidebar_idle: Option<Task<()>>,
    _notification_clicks: Option<Task<()>>,
}

impl EventEmitter<crate::monitor::OpenWorkspace> for Project {}
#[derive(Clone, Copy)]
enum ProjectEvent {
    Initialize,
    Selected,
    Close,
    CheckUpdate,
    RestartUpdated,
    Sessions,
}
impl EventEmitter<ProjectEvent> for Project {}

impl Project {
    fn set_dock(&mut self, dock: Dock, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let right_layout_changed = matches!(dock, Dock::Specs | Dock::Changes);
        if right_layout_changed && self.specs_open {
            self.specs_scroll.remember();
        }
        match dock {
            Dock::Projects => {
                self.project_scroll.visibility(self.projects_open, open);
                self.projects_open = open;
            }
            Dock::Specs => {
                self.specs_scroll.visibility(self.specs_open, open);
                self.specs_open = open;
            }
            Dock::Changes => {
                self.changes_open = open;
            }
        }
        if right_layout_changed && self.specs_open {
            self.specs_scroll.request_restore();
        }
        self.update_sidebar_pointer(window, cx);
        dismiss_tooltips(window, cx);
        // Not request_animation_frame: it needs a rendering view and panics in a
        // click handler. refresh + notify already schedule the next frame.
        window.refresh();
        cx.notify();
    }

    fn grid_content(&self, cx: &App) -> impl IntoElement {
        let visible = self.visible_ids();
        let count = visible.len();
        let columns = if count <= 1 {
            1
        } else if count <= 4 {
            2
        } else {
            3
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .grid()
            .grid_cols(columns as u16)
            .grid_rows(count.div_ceil(columns).max(1) as u16)
            .children(visible.iter().filter_map(|id| {
                self.terminals.get(id).map(|session| {
                    div()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px(px(SPACE_2))
                                .py(px(SPACE_1))
                                .text_size(px(DETAIL_TEXT))
                                .child(id.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .relative()
                                .overflow_hidden()
                                .child(session.element(id.clone(), None, cx)),
                        )
                })
            }))
            .when(count == 0, |grid| {
                grid.child(empty("No task has a terminal."))
            })
    }
}

impl Render for Project {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_files(window, cx);
        self.live_panel_widths = self.panel_widths.effective(
            window.viewport_size().width.into(),
            self.projects_open,
            self.specs_open || self.changes_open,
            self.panes
                .tree
                .minimum((
                    self.pane_minimum.width.into(),
                    self.pane_minimum.height.into(),
                ))
                .0,
        );
        if self.grid.is_some() {
            return div()
                .size_full()
                .flex()
                .bg(rgb(BACKGROUND))
                .text_color(rgb(TEXT))
                .text_size(px(UI_TEXT))
                .capture_any_mouse_down(cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    view.icon_tooltips.borrow_mut().suppress_at(event.position);
                    dismiss_tooltips(window, cx);
                    cx.notify();
                }))
                .child(self.projects(window, cx))
                .child(self.grid_content(cx))
                .children(self.settle_confirmation(cx))
                .into_any_element();
        }
        let mut pane_size = terminal_size(
            window.viewport_size(),
            self.live_panel_widths.0,
            self.live_panel_widths.1,
        );
        if self.daemon_update.visible() {
            pane_size.height = (pane_size.height - px(ROW * 2.)).max(px(1.));
        }
        self.pane_area = size(pane_size.width, pane_size.height + px(TAB_HEIGHT));
        self.pane_minimum = self.minimum_pane_size(window, cx);
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .key_context("TreadleWorkbench")
            .track_focus(&self.tab_focus)
            .on_action(cx.listener(|view, _: &NewShell, window, cx| {
                view.new_shell(view.selected.clone(), window, cx)
            }))
            .on_action(
                cx.listener(|view, _: &CloseTab, window, cx| view.close_active_tab(window, cx)),
            )
            .on_action(cx.listener(|view, _: &SplitRight, window, cx| {
                view.split_focused(crate::panes::Zone::Right, window, cx)
            }))
            .on_action(cx.listener(|view, _: &SplitDown, window, cx| {
                view.split_focused(crate::panes::Zone::Bottom, window, cx)
            }))
            .on_action(cx.listener(|view, _: &PaneLeft, window, cx| {
                view.navigate_pane(crate::panes::Zone::Left, window, cx)
            }))
            .on_action(cx.listener(|view, _: &PaneRight, window, cx| {
                view.navigate_pane(crate::panes::Zone::Right, window, cx)
            }))
            .on_action(cx.listener(|view, _: &PaneUp, window, cx| {
                view.navigate_pane(crate::panes::Zone::Top, window, cx)
            }))
            .on_action(cx.listener(|view, _: &PaneDown, window, cx| {
                view.navigate_pane(crate::panes::Zone::Bottom, window, cx)
            }))
            .on_action(
                cx.listener(|view, _: &PreviousTab, window, cx| {
                    view.cycle_pane_tab(-1, window, cx)
                }),
            )
            .on_action(
                cx.listener(|view, _: &NextTab, window, cx| view.cycle_pane_tab(1, window, cx)),
            )
            .capture_any_mouse_down(cx.listener(|view, event: &MouseDownEvent, window, cx| {
                view.icon_tooltips.borrow_mut().suppress_at(event.position);
                dismiss_tooltips(window, cx);
                cx.notify();
            }))
            .capture_any_mouse_up(|_, window, cx| dismiss_tooltips(window, cx))
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
                    view.drop_zone = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    view.icon_tooltips
                        .borrow_mut()
                        .suppress_at(window.mouse_position());
                    dismiss_tooltips(window, cx);
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                if view
                    .icon_tooltips
                    .borrow_mut()
                    .pointer_moved(event.position)
                {
                    cx.notify();
                }
            }))
            .child(self.title_bar(cx))
            .children(self.settle_confirmation(cx))
            .when(self.daemon_update.visible(), |body| {
                body.child(self.update_banner(cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .when(self.projects_open, |body| {
                        if self.managed {
                            body.child(div().w(px(self.live_panel_widths.0)).flex_none())
                        } else {
                            body.child(self.projects(window, cx))
                        }
                    })
                    .child(self.center(pane_size, cx))
                    .when(self.specs_open || self.changes_open, |body| {
                        body.child(
                            div()
                                .w(px(self.live_panel_widths.1))
                                .h_full()
                                .min_h_0()
                                .overflow_hidden()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .bg(rgb(PANEL))
                                .border_l_1()
                                .border_color(rgb(BORDER))
                                .when(self.specs_open, |dock| {
                                    dock.child(
                                        div()
                                            .flex_basis(px(0.))
                                            .flex_grow(3.)
                                            .min_h_0()
                                            .overflow_hidden()
                                            .flex()
                                            .flex_col()
                                            .bg(rgb(BACKGROUND))
                                            .child(self.inspector_tabs(cx))
                                            .child(if self.inspector_tab == InspectorTab::Merge {
                                                self.merges(cx)
                                            } else if self.inspector_tab == InspectorTab::Files {
                                                div()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .child(self.files_tree.clone())
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .child(self.specs(window, cx))
                                                    .into_any_element()
                                            }),
                                    )
                                })
                                .when(self.changes_open, |dock| {
                                    dock.child(
                                        div()
                                            .flex_basis(px(0.))
                                            .flex_grow(2.)
                                            .min_h_0()
                                            .overflow_hidden()
                                            .border_t_1()
                                            .border_color(rgb(BORDER))
                                            .child(self.changes(cx)),
                                    )
                                }),
                        )
                    }),
            )
            .child(if self.managed {
                window_chrome::status_bar(
                    self.status_controls(cx),
                    cx.listener(|_, _, _, cx| cx.emit(ProjectEvent::Sessions)),
                )
            } else {
                window_chrome::status_surface().child(crate::monitor::status_bar(
                    self.status_controls(cx).into_any_element(),
                    self.panels.clone(),
                    self.projects_open,
                    self.live_panel_widths.0,
                    self.selected.clone(),
                    cx,
                ))
            })
            .when(self.projects_open, |body| {
                body.child(self.side_divider(
                    crate::panel_widths::Side::Projects,
                    window.viewport_size(),
                    cx,
                ))
            })
            .when(self.specs_open || self.changes_open, |body| {
                body.child(self.side_divider(
                    crate::panel_widths::Side::Inspector,
                    window.viewport_size(),
                    cx,
                ))
            })
            .when(self.rename_shell.is_some(), |body| {
                body.child(self.rename_shell_dialog(cx))
            })
            .when(self.plan_dialog.is_some(), |body| {
                body.child(self.plan_note_dialog(cx))
            })
            .into_any_element()
    }
}

fn scroll_view(id: String, scroll: &PanelScroll, content: impl IntoElement) -> Div {
    let restore = scroll.restore.clone();
    let handle = scroll.handle.clone();
    // ScrollArea's bounce may paint outside its viewport; this outer mask also
    // clips hit testing, so offscreen plan rows cannot overlap the Changes pane.
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .relative()
        .overflow_hidden()
        .child(
            ScrollArea::new(SharedString::from(id))
                .track(&scroll.handle)
                .absolute()
                .size_full()
                .child(content),
        )
        .child(
            canvas(
                move |_, window, cx| {
                    if let Some(offset) = restore.take() {
                        let handle = handle.clone();
                        window.defer(cx, move |window, _| {
                            handle.set_offset(offset);
                            window.refresh();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

#[derive(Default)]
struct PanelScroll {
    handle: ScrollHandle,
    saved: Point<Pixels>,
    restore: Rc<Cell<Option<Point<Pixels>>>>,
}

impl PanelScroll {
    fn remember(&mut self) {
        if self.restore.get().is_some() {
            return;
        }
        let current = self.handle.offset();
        let bottom = -self.handle.max_offset().y;
        // An expanded panel may temporarily fit all content and clamp its
        // live offset. Keep the saved position for when the split returns.
        if !(self.saved.y < current.y && f32::from(current.y - bottom).abs() <= 1.) {
            self.saved = current;
        }
    }

    fn request_restore(&self) {
        self.restore.set(Some(self.saved));
    }

    fn visibility(&mut self, was_open: bool, open: bool) {
        if was_open && !open {
            self.remember();
        } else if !was_open && open {
            // A dock remount can attach a fresh element offset to this handle.
            // Restore our snapshot only after that first layout has attached it.
            self.request_restore();
        }
    }
}

fn header(label: &'static str) -> Div {
    div()
        .h(px(TAB_HEIGHT))
        .px(px(SPACE_2))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(SPACE_1))
        .bg(rgb(PANEL))
        .border_b_1()
        .border_color(rgb(BORDER))
        .text_size(px(SMALL_TEXT))
        .child(label)
}

fn empty(label: &'static str) -> Div {
    div()
        .p(px(SPACE_2))
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .child(label)
}

fn truncated(label: String) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(label)
}

fn disclosure_button(id: impl Into<SharedString>, open: bool, label: String) -> Button {
    Button::new(id.into())
        .ghost()
        .w(px(ICON))
        .h(px(CONTROL))
        .p_0()
        .flex_none()
        .bg(transparent_black())
        .accessibility_label(label)
        .child(chevron(open))
}

fn row_button(id: impl Into<SharedString>, selected: bool) -> Button {
    Button::new(id.into())
        .ghost()
        .w_full()
        .h_auto()
        .min_h(px(ROW))
        .px(px(SPACE_2))
        .py(px(SPACE_1))
        .justify_start()
        .gap(px(SPACE_1))
        .rounded(px(0.))
        .font_normal()
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(TEXT))
        .selected(selected)
        .bg(transparent_black())
}

fn icon(name: IconName) -> Icon {
    Icon::from(name).size(px(ICON))
}
fn chevron(open: bool) -> Icon {
    icon(if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    })
    .text_color(rgb(MUTED))
}
fn expanded(open: bool) -> &'static str {
    if open { "expanded" } else { "collapsed" }
}

fn icon_button(
    id: &'static str,
    name: IconName,
    label: &'static str,
    tooltips: &Rc<RefCell<IconTooltips>>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let click_state = tooltips.clone();
    icon_trigger(id, name, label, tooltips).on_click(move |event, window, cx| {
        click_state.borrow_mut().suppressed.insert(id);
        dismiss_tooltips(window, cx);
        window.refresh();
        on_click(event, window, cx);
    })
}

fn icon_trigger(
    id: &'static str,
    name: IconName,
    label: &'static str,
    tooltips: &Rc<RefCell<IconTooltips>>,
) -> Button {
    let hover_state = tooltips.clone();
    let bounds_state = tooltips.clone();
    let trigger = Rc::new(TooltipTrigger::new(
        SharedString::from(format!("{id}-tooltip")).into(),
        Some(Placement::Bottom),
        move |cx| LiveTooltip::build(TooltipText::Label(action_hint(label)), cx),
    ));
    let track_bounds = trigger.track_bounds();
    Button::new(id)
        .ghost()
        .relative()
        .w(px(CONTROL))
        .h(px(CONTROL))
        .p_0()
        .flex_none()
        .rounded(px(2.))
        .text_color(rgb(MUTED))
        .accessibility_label(label)
        .on_hover(move |hovered, window, cx| {
            let (changed, suppressed) = {
                let mut state = hover_state.borrow_mut();
                let changed = state.pointer_moved(window.mouse_position());
                (changed, state.suppressed.contains(id))
            };
            if suppressed {
                dismiss_tooltips(window, cx);
            } else {
                trigger.hovered(*hovered, window, cx);
            }
            if changed {
                window.refresh();
            }
        })
        .child(icon(name))
        .child(
            canvas(
                move |bounds, window, cx| {
                    // The absolute child fills the button's inner box; include its
                    // one-pixel border when deciding whether the pointer has left.
                    let bounds = Bounds::new(
                        bounds.origin - point(px(1.), px(1.)),
                        size(bounds.size.width + px(2.), bounds.size.height + px(2.)),
                    );
                    track_bounds(bounds, window, cx);
                    bounds_state.borrow_mut().bounds.insert(id, bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

fn tab_bar_trigger(
    id: &'static str,
    name: IconName,
    label: &'static str,
    tooltips: &Rc<RefCell<IconTooltips>>,
) -> Button {
    icon_trigger(id, name, label, tooltips)
        .w(px(TAB_HEIGHT))
        .h(px(TAB_HEIGHT))
        .rounded_none()
        .border_0()
        .border_l_1()
        .border_color(rgb(BORDER))
        .hover(|style| style.bg(rgb(HOVER)))
}

fn dock_button(
    id: &'static str,
    name: IconName,
    label: &'static str,
    open: bool,
    tooltips: &Rc<RefCell<IconTooltips>>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    icon_button(id, name, label, tooltips, on_click)
        .selected(open)
        .when(open, |button| {
            button.bg(rgb(SELECTED)).text_color(rgb(ACCENT))
        })
        .when(!open, |button| button.opacity(0.7))
}

#[derive(Default)]
struct IconTooltips {
    bounds: HashMap<&'static str, Bounds<Pixels>>,
    suppressed: HashSet<&'static str>,
    sidebar_pause: Option<Point<Pixels>>,
    fixture_collision_shown: bool,
}

impl IconTooltips {
    fn suppress_at(&mut self, position: Point<Pixels>) {
        self.suppressed.extend(
            self.bounds
                .iter()
                .filter(|(_, bounds)| bounds.contains(&position))
                .map(|(id, _)| *id),
        );
    }

    fn pointer_moved(&mut self, position: Point<Pixels>) -> bool {
        let resumed = self.sidebar_pause.is_some_and(|paused| paused != position);
        if resumed {
            self.sidebar_pause = None;
        }
        let before = self.suppressed.len();
        self.suppressed.retain(|id| {
            self.bounds
                .get(id)
                .is_some_and(|bounds| bounds.contains(&position))
        });
        resumed || self.suppressed.len() != before
    }
}

fn dismiss_tooltips(window: &mut Window, cx: &mut App) {
    if let Some(overlay) = gpui_cn::TooltipHost::overlay(window, cx) {
        overlay.update(cx, |overlay, cx| overlay.hide(cx));
        // A click can replace its trigger under a stationary pointer. Cancel a
        // fresh hover request created by that layout as well as the visible tip.
        window.on_next_frame(move |_, cx| overlay.update(cx, |overlay, cx| overlay.hide(cx)));
    }
}

enum TooltipText {
    Status(WeakEntity<Project>, String),
    AgentStatus(WeakEntity<Project>, String),
    Label(&'static str),
    Name(String),
    Project(WeakEntity<Project>),
    Agent(WeakEntity<Project>, String),
    Review(WeakEntity<Project>, String),
    Workspace(WeakEntity<Project>, String),
    SpecTask(WeakEntity<Project>, String),
    File(WeakEntity<Project>, String),
}

impl TooltipText {
    fn owner(&self) -> Option<Entity<Project>> {
        match self {
            Self::Label(_) | Self::Name(_) => None,
            Self::Project(owner)
            | Self::Status(owner, _)
            | Self::AgentStatus(owner, _)
            | Self::Agent(owner, _)
            | Self::Review(owner, _)
            | Self::Workspace(owner, _)
            | Self::SpecTask(owner, _)
            | Self::File(owner, _) => owner.upgrade(),
        }
    }

    fn status(&self, cx: &App) -> Option<crate::workspace_status::WorkspaceStatus> {
        let (Self::Status(_, id) | Self::AgentStatus(_, id)) = self else {
            return None;
        };
        self.owner()?
            .read(cx)
            .state
            .as_ref()?
            .workspace(id)
            .map(|task| match self {
                Self::AgentStatus(..) => crate::workspaces::agent_presentation(task),
                _ => task.workspace_status.clone(),
            })
    }

    fn current(&self, cx: &App) -> String {
        match self {
            Self::Status(..) | Self::AgentStatus(..) => self
                .status(cx)
                .map(|status| status.short_name().into())
                .unwrap_or_else(|| "Workspace no longer available".into()),
            Self::Label(label) => (*label).into(),
            Self::Name(text) => crate::short_text::clip(text, crate::short_text::Limit::Tooltip),
            Self::Project(_) => self
                .owner()
                .and_then(|owner| {
                    let owner = owner.read(cx);
                    owner.state.as_ref().map(|state| {
                        owner
                            .tree_activity
                            .project_hint(state, crate::workspace_report::now_ms())
                    })
                })
                .unwrap_or_else(|| "Idle".into()),
            Self::Agent(_, id) => self
                .owner()
                .and_then(|owner| {
                    owner.read(cx).state.as_ref().and_then(|state| {
                        state
                            .workspace(id)
                            .map(|task| crate::workspaces::phase_hint(state, task))
                    })
                })
                .unwrap_or_else(|| "Agent no longer available".into()),
            Self::Review(_, id) => self
                .owner()
                .and_then(|owner| {
                    owner.read(cx).state.as_ref().and_then(|state| {
                        state
                            .tasks
                            .iter()
                            .find(|task| task.id == *id)
                            .and_then(|task| spec_tree::task_review(state, task))
                            .map(|review| review.hint())
                    })
                })
                .unwrap_or_else(|| "Review no longer available".into()),
            Self::Workspace(_, id) => self
                .owner()
                .and_then(|owner| {
                    let owner = owner.read(cx);
                    owner.state.as_ref().and_then(|state| {
                        state.workspace(id).map(|task| {
                            let members = crate::workspaces::agents(state, id);
                            let mut projected = task.clone();
                            projected.progress = crate::workspaces::progress(&members);
                            let activity = owner.tree_activity.workspace(
                                state,
                                id,
                                crate::workspace_report::now_ms(),
                            );
                            workspace_tooltip(&projected, activity)
                        })
                    })
                })
                .unwrap_or_else(|| "Workspace no longer available".into()),
            Self::SpecTask(_, id) => self
                .owner()
                .and_then(|owner| {
                    owner
                        .read(cx)
                        .state
                        .as_ref()?
                        .workspace(id)
                        .map(spec_tree::spec_task_tooltip)
                })
                .unwrap_or_else(|| "Workspace no longer available".into()),
            Self::File(_, path) => self
                .owner()
                .and_then(|owner| {
                    owner
                        .read(cx)
                        .diff
                        .as_ref()
                        .and_then(|diff| diff.files.iter().find(|file| &file.path == path))
                        .map(|file| file_tooltip(&file.path))
                })
                .unwrap_or_else(|| "No longer changed".into()),
        }
    }
}

struct LiveTooltip {
    text: TooltipText,
    _observe: Option<Subscription>,
}

impl LiveTooltip {
    fn build(text: TooltipText, cx: &mut App) -> AnyView {
        cx.new(|cx| {
            let observe = text
                .owner()
                .map(|owner| cx.observe(&owner, |_, _, cx| cx.notify()));
            Self {
                text,
                _observe: observe,
            }
        })
        .into()
    }
}

impl Render for LiveTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("workbench-tooltip")
            .test_support()
            .aria_label(self.text.current(cx))
            .role(Role::Tooltip)
            .max_w(px(TOOLTIP_MAX_WIDTH))
            .h_auto()
            .px(px(SPACE_3))
            .py(px(SPACE_2))
            .bg(rgb(TAB_BAR))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(ROW_RADIUS))
            .text_color(rgb(TEXT))
            .text_size(px(SMALL_TEXT))
            .whitespace_nowrap()
            .when(
                matches!(
                    self.text,
                    TooltipText::Name(_) | TooltipText::SpecTask(..) | TooltipText::Workspace(..)
                ),
                |tooltip| tooltip.whitespace_normal(),
            )
            .overflow_hidden()
            .child(self.text.current(cx))
    }
}

fn file_tooltip(path: &str) -> String {
    crate::short_text::clip(
        std::path::Path::new(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
        crate::short_text::Limit::Tooltip,
    )
}

fn action_hint(label: &'static str) -> &'static str {
    match label {
        "Settings" => "Settings ⌘,",
        "New workspace" => "New workspace ⌘N",
        "Open project…" => "Open project… ⌘O",
        _ => label,
    }
}

#[derive(Clone, Copy)]
enum Dock {
    Projects,
    Specs,
    Changes,
}

fn terminal_size(viewport: Size<Pixels>, projects: f32, inspector: f32) -> Size<Pixels> {
    size(
        (viewport.width - px(projects) - px(inspector)).max(px(1.)),
        (viewport.height - px(TITLE_HEIGHT + TAB_HEIGHT + STATUS_HEIGHT)).max(px(1.)),
    )
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tooltip_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn closing_either_dock_gives_its_width_to_the_terminal() {
        use gpui_kit::{px, size};
        let viewport = size(px(1418.), px(920.));
        let both = terminal_size(viewport, PROJECT_WIDTH, INSPECTOR_WIDTH);
        let no_left = terminal_size(viewport, 0., INSPECTOR_WIDTH);
        let no_right = terminal_size(viewport, PROJECT_WIDTH, 0.);
        let neither = terminal_size(viewport, 0., 0.);
        assert_eq!(both.width, px(788.));
        assert_eq!(no_left.width, px(1038.));
        assert_eq!(no_right.width, px(1168.));
        assert_eq!(neither.width, px(1418.));
        assert_eq!(
            terminal_size(viewport, PROJECT_WIDTH, INSPECTOR_WIDTH),
            both
        );
        assert_eq!(both.height, neither.height);
    }

    #[test]
    fn narrowed_panels_return_the_exact_freed_width_to_terminals() {
        let viewport = size(px(1440.), px(920.));
        let old = terminal_size(viewport, PROJECT_WIDTH, INSPECTOR_WIDTH);
        let resized = terminal_size(viewport, 180., 260.);
        assert_eq!(resized.width - old.width, px(190.));
    }

    #[test]
    fn icon_tooltip_remains_suppressed_until_a_physical_pointer_exit() {
        use gpui_kit::{Bounds, point, px, size};
        let mut tips = IconTooltips::default();
        tips.bounds.insert(
            "projects",
            Bounds::new(point(px(0.), px(0.)), size(px(24.), px(24.))),
        );
        tips.bounds.insert(
            "changes",
            Bounds::new(point(px(40.), px(0.)), size(px(24.), px(24.))),
        );
        let inside = point(px(12.), px(12.));
        tips.suppress_at(inside);
        assert!(tips.suppressed.contains("projects"));
        assert!(!tips.suppressed.contains("changes"));
        // Press/hover callbacks and re-renders under a stationary pointer do
        // not count as leaving the button, even if GPUI reports hover=false.
        for _ in 0..10 {
            assert!(!tips.pointer_moved(inside));
            assert!(tips.suppressed.contains("projects"));
        }
        assert!(tips.pointer_moved(point(px(30.), px(12.))));
        assert!(!tips.suppressed.contains("projects"));
        assert!(!tips.pointer_moved(inside));
        assert!(tips.suppressed.is_empty());
    }

    #[test]
    fn closing_a_menu_suppresses_sidebar_tooltips_until_pointer_motion() {
        use gpui_kit::{point, px};
        let position = point(px(40.), px(90.));
        let mut tips = IconTooltips {
            sidebar_pause: Some(position),
            ..Default::default()
        };
        for _ in 0..4 {
            assert!(!tips.pointer_moved(position));
            assert!(tips.sidebar_pause.is_some());
        }
        assert!(tips.pointer_moved(position + point(px(1.), px(0.))));
        assert!(tips.sidebar_pause.is_none());
    }

    #[test]
    fn panel_scroll_restores_its_snapshot_after_the_entire_dock_remounts() {
        use gpui_kit::{point, px};
        let mut scroll = PanelScroll::default();
        let attached_handle = scroll.handle.clone();
        let offset = point(px(0.), px(-240.));
        attached_handle.set_offset(offset);
        scroll.visibility(true, false);
        // Simulate a new element attaching its fresh offset to the live handle.
        attached_handle.set_offset(point(px(0.), px(0.)));
        scroll.visibility(false, true);
        assert_eq!(scroll.restore.get(), Some(offset));
        scroll.handle.set_offset(scroll.restore.take().unwrap());
        assert_eq!(attached_handle.offset(), offset);
        assert!(scroll.restore.get().is_none());
        // Showing only Specs can temporarily fit everything (max_offset=0).
        // Restoring Changes afterwards must recover the original split offset.
        attached_handle.set_offset(point(px(0.), px(0.)));
        scroll.remember();
        scroll.request_restore();
        assert_eq!(scroll.restore.take(), Some(offset));
        let next = point(px(0.), px(-320.));
        attached_handle.set_offset(next);
        scroll.visibility(true, false);
        attached_handle.set_offset(point(px(0.), px(0.)));
        scroll.visibility(false, true);
        assert_eq!(scroll.restore.take(), Some(next));
    }
}
