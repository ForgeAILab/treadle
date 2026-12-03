//! A bounded terminal surface whose PTY follows settled pane geometry.

use gpui_kit::prelude::FluentBuilder as _;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use std::{cell::Cell, rc::Rc, sync::mpsc::Sender};

use gpui_cn::terminal::{Geometry, Terminal, TerminalState, TerminalStatus, Viewport};
use gpui_cn::{ContextMenu, MenuEntry, MenuItem, MenuState};
use gpui_kit::AppContext as _;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::base::Disableable as _;
use gpui_kit::{
    AnyElement, App, Bounds, Entity, InteractiveElement as _, IntoElement, ParentElement, Pixels,
    Role, ScrollEvent, SharedString, Size, Styled, Window, canvas, div, px, rgb, size,
};
use gpui_kit::{DispatchPhase, HitboxBehavior};

use crate::theme::{BACKGROUND, MUTED, SMALL_TEXT, TERMINAL_PADDING_X, TERMINAL_PADDING_Y};

type Layout = (Size<Pixels>, Viewport);

pub(crate) struct PassiveSource<S> {
    source: S,
    control: StreamLiveness,
}
impl<S> PassiveSource<S> {
    pub(crate) fn new(source: S, control: StreamLiveness) -> Self {
        Self { source, control }
    }
}
struct PassiveHandle {
    inner: Box<dyn gpui_cn::terminal::FrameHandle>,
    control: StreamLiveness,
    pane: Arc<Mutex<Viewport>>,
    applied: Cell<Viewport>,
    closed: Arc<AtomicBool>,
    last: Arc<Mutex<Option<Arc<gpui_cn::terminal::TerminalSnapshot>>>>,
    sink: gpui_cn::terminal::FrameSink,
}
impl Drop for PassiveHandle {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.inner.close();
    }
}
impl PassiveHandle {
    fn sync(&self) {
        let pane = *self.pane.lock().unwrap();
        let view = self
            .control
            .passive_grid()
            .and_then(|(cols, rows)| {
                Viewport::new(cols, rows, pane.cell_width(), pane.cell_height())
            })
            .unwrap_or(pane);
        if self.applied.replace(view) != view {
            self.inner.resize(view);
        }
    }
}
fn fit_view(
    snapshot: &gpui_cn::terminal::TerminalSnapshot,
    pane: Viewport,
) -> Arc<gpui_cn::terminal::TerminalSnapshot> {
    let mut snapshot = snapshot.clone();
    let mut frame = (*snapshot.frame).clone();
    frame.viewport = pane;
    frame.rows = frame
        .rows
        .iter()
        .take(pane.rows() as usize)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    frame.cursor.visible &= frame.cursor.row < pane.rows() && frame.cursor.column < pane.columns();
    snapshot.frame = Arc::new(frame);
    Arc::new(snapshot)
}
impl<S: gpui_cn::terminal::FrameSource> gpui_cn::terminal::FrameSource for PassiveSource<S> {
    fn start(
        self: Box<Self>,
        sink: gpui_cn::terminal::FrameSink,
        options: gpui_cn::terminal::StartOptions,
    ) -> std::io::Result<Box<dyn gpui_cn::terminal::FrameHandle>> {
        let pane = Arc::new(Mutex::new(options.viewport()));
        let (proxy, updates) = gpui_cn::terminal::FrameSink::new();
        let parse_view = self
            .control
            .passive_grid()
            .and_then(|(cols, rows)| {
                Viewport::new(
                    cols,
                    rows,
                    options.viewport().cell_width(),
                    options.viewport().cell_height(),
                )
            })
            .unwrap_or(options.viewport());
        let inner = Box::new(self.source)
            .start(proxy.clone(), options.clone().with_viewport(parse_view))?;
        let fitting = pane.clone();
        let control = self.control.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let stopped = closed.clone();
        let last = Arc::new(Mutex::new(None));
        let previous = last.clone();
        let fitted_sink = sink.clone();
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                if updates.try_recv().is_err() {
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
                if let Some(snapshot) = proxy.take() {
                    *previous.lock().unwrap() = Some(snapshot.clone());
                    let snapshot = if control.passive_grid().is_some() {
                        let pane = *fitting.lock().unwrap();
                        fit_view(&snapshot, pane)
                    } else {
                        snapshot
                    };
                    sink.publish(snapshot);
                }
            }
        });
        Ok(Box::new(PassiveHandle {
            inner,
            control: self.control,
            pane,
            applied: Cell::new(parse_view),
            closed,
            last,
            sink: fitted_sink,
        }))
    }
}
impl gpui_cn::terminal::FrameHandle for PassiveHandle {
    fn input(
        &self,
        input: gpui_cn::terminal::TerminalInput,
    ) -> Result<(), gpui_cn::terminal::InputRejected> {
        self.inner.input(input)
    }
    fn input_backlog(&self) -> usize {
        self.inner.input_backlog()
    }
    fn resize(&self, viewport: Viewport) {
        *self.pane.lock().unwrap() = viewport;
        self.sync();
        if self.control.passive_grid().is_some()
            && let Some(snapshot) = self.last.lock().unwrap().as_ref()
        {
            self.sink.publish(fit_view(snapshot, viewport));
        }
    }
    fn set_visible(&self, visible: bool) {
        self.sync();
        self.inner.set_visible(visible);
    }
    fn request_frame(&self) {
        self.sync();
        self.inner.request_frame();
    }
    fn set_colors(&self, colors: gpui_cn::terminal::TerminalColors) {
        self.inner.set_colors(colors);
    }
    fn set_cursor(&self, shape: gpui_cn::terminal::frame::CursorShape, blinking: bool) {
        self.inner.set_cursor(shape, blinking);
    }
    fn copy(
        &self,
        selection: gpui_cn::terminal::frame::CellSelection,
    ) -> Option<gpui_kit::base::async_util::Receiver<std::io::Result<String>>> {
        self.inner.copy(selection)
    }
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.inner.close();
    }
}

const SCRIM_FADE: Duration = Duration::from_millis(150);
const SCRIM_STRENGTH: f32 = 0.9;

#[derive(Clone, Default)]
pub(crate) struct StreamLiveness(Arc<Mutex<StreamProgress>>);

#[derive(Default)]
struct StreamProgress {
    history_before: Option<u64>,
    passive_grid: Option<(u16, u16)>,
    deliveries: u64,
    acknowledged_delivery: u64,
    daemon_output: Option<u64>,
    waiting_since: Option<Instant>,
    closed: bool,
    app_closed: bool,
    notice: Option<&'static str>,
    retry_after: Option<Instant>,
}

impl StreamLiveness {
    pub(crate) fn passive_grid(&self) -> Option<(u16, u16)> {
        self.0.lock().unwrap().passive_grid
    }
    pub(crate) fn set_passive_grid(&self, grid: Option<(u16, u16)>) {
        self.0.lock().unwrap().passive_grid = grid;
    }
    pub(crate) fn checkpoint(&self, before: Option<u64>) {
        self.0.lock().unwrap().history_before = before;
    }
    fn history_before(&self) -> Option<u64> {
        self.0.lock().unwrap().history_before
    }
    pub(crate) fn delivered(&self) {
        let mut progress = self.0.lock().unwrap();
        progress.deliveries = progress.deliveries.wrapping_add(1);
        progress.waiting_since = None;
        progress.notice = None;
        progress.retry_after = None;
    }

    pub(crate) fn closed(&self) {
        self.0.lock().unwrap().closed = true;
    }

    pub(crate) fn app_closed(&self) {
        self.0.lock().unwrap().app_closed = true;
    }

    pub(crate) fn observe(&self, daemon_output: Option<u64>, now: Instant) -> Option<&'static str> {
        let mut progress = self.0.lock().unwrap();
        // Fresh state polls correlate daemon output advances with stream deliveries;
        // the watchdog only measures the local wait, never either wall clock.
        if progress.deliveries != progress.acknowledged_delivery || daemon_output.is_none() {
            progress.waiting_since = None;
        } else if daemon_output != progress.daemon_output {
            progress.waiting_since.get_or_insert(now);
        }
        progress.daemon_output = daemon_output;
        progress.acknowledged_delivery = progress.deliveries;
        drop(progress);
        self.current(now)
    }

    pub(crate) fn current(&self, now: Instant) -> Option<&'static str> {
        let mut progress = self.0.lock().unwrap();
        if progress.app_closed {
            return None;
        }
        if progress.closed {
            progress.notice = Some("Terminal stream closed");
        } else if progress
            .waiting_since
            .is_some_and(|since| now.saturating_duration_since(since) >= Duration::from_secs(3))
        {
            progress.notice = Some("Terminal output delayed");
        }
        progress.notice
    }

    pub(crate) fn should_reconnect(&self, now: Instant) -> bool {
        let progress = self.0.lock().unwrap();
        !progress.app_closed
            && progress.notice.is_some()
            && progress.retry_after.is_none_or(|after| now >= after)
    }

    pub(crate) fn retrying(&self, notice: &'static str, now: Instant) {
        let mut progress = self.0.lock().unwrap();
        if progress.deliveries != 0 {
            return;
        }
        progress.notice = Some(notice);
        progress.retry_after = Some(now + Duration::from_secs(3));
    }
}

#[derive(Clone, Copy, Default)]
struct TerminalScrim {
    target: Option<bool>,
    from: f32,
    since: Option<Instant>,
}

impl TerminalScrim {
    fn sample(&mut self, dimmed: bool, now: Instant, reduced_motion: bool) -> f32 {
        let target = f32::from(u8::from(dimmed));
        let current = self.since.map_or(self.from, |since| {
            let progress =
                (now.duration_since(since).as_secs_f32() / SCRIM_FADE.as_secs_f32()).min(1.);
            let previous_target = f32::from(u8::from(self.target == Some(true)));
            self.from + (previous_target - self.from) * progress
        });
        if self.target.is_none() || reduced_motion {
            self.from = target;
            self.since = None;
        } else if self.target != Some(dimmed) {
            self.from = current;
            self.since = Some(now);
        } else if current == target {
            self.from = target;
            self.since = None;
        }
        self.target = Some(dimmed);
        if self.since.is_some() {
            current
        } else {
            self.from
        }
    }
}

#[cfg(test)]
#[path = "terminal_pane_interaction_tests.rs"]
mod interaction_tests;

#[cfg(test)]
#[path = "terminal_copy_tests.rs"]
mod copy_tests;

#[derive(Clone, Copy, Default)]
struct ResizeTracker {
    candidate: Option<Layout>,
    committed: Option<Layout>,
}

#[derive(Debug, PartialEq)]
enum Measurement {
    Waiting,
    Unchanged,
    Resize(Viewport),
}

impl ResizeTracker {
    fn reveal(&mut self) {
        // Cached sessions still own their last PTY size. A remount must not
        // turn an unchanged layout (or a pending old sample) into a resize.
        self.candidate = None;
    }

    fn measure(&mut self, layout: Layout, expected: Option<Size<Pixels>>) -> Measurement {
        if expected.is_some_and(|size| {
            f32::from(size.width - layout.0.width).abs() > 1.
                || f32::from(size.height - layout.0.height).abs() > 1.
        }) {
            self.candidate = None;
            return Measurement::Waiting;
        }
        if self.committed == Some(layout) {
            self.candidate = None;
            return Measurement::Unchanged;
        }
        if self.committed.is_none() && expected == Some(layout.0) {
            // A fresh pane matching the authoritative content size cannot be
            // a cached, stale layout. The engine acknowledgement still gates replay.
            self.committed = Some(layout);
            self.candidate = None;
            return Measurement::Resize(layout.1);
        }
        if self.candidate == Some(layout) {
            self.committed = Some(layout);
            self.candidate = None;
            Measurement::Resize(layout.1)
        } else {
            self.candidate = Some(layout);
            Measurement::Waiting
        }
    }
}

pub struct Session {
    pub(crate) passive_base_font: Rc<Cell<Option<Pixels>>>,
    pub(crate) history: Option<Entity<HistoryView>>,
    pub option_as_meta: bool,
    pub terminal: Entity<TerminalState>,
    pub snapshot: bool,
    pub wake_input: Option<Entity<WakeInput>>,
    pub(crate) stream_health: StreamLiveness,
    input: crate::terminal_input::InputHandle,
    resize: Sender<Viewport>,
    output: Arc<AtomicBool>,
    live_output: Arc<AtomicBool>,
    measured: Rc<Cell<ResizeTracker>>,
    pub menu: Entity<MenuState>,
    pub tab_menu: Entity<MenuState>,
    reset: Rc<dyn Fn(&mut Window, &mut App)>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    scroll_pending: Rc<Cell<f32>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.input.close();
    }
}

impl Session {
    pub fn new(
        terminal: Entity<TerminalState>,
        stream: crate::daemon::TerminalStream,
        snapshot: bool,
        input: crate::terminal_input::InputHandle,
        cx: &mut App,
        reset: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            history: None,
            passive_base_font: Rc::default(),
            option_as_meta: true,
            terminal,
            snapshot,
            wake_input: None,
            stream_health: StreamLiveness::default(),
            input,
            resize: stream.resize,
            output: stream.output,
            live_output: stream.live_output,
            measured: Rc::default(),
            menu: cx.new(MenuState::new),
            tab_menu: cx.new(MenuState::new),
            reset: Rc::new(reset),
            bounds: Rc::default(),
            scroll_pending: Rc::default(),
        }
    }

    pub fn path_at(
        &self,
        position: gpui_kit::Point<Pixels>,
        window: &mut Window,
        cx: &App,
    ) -> Option<String> {
        let bounds = self.bounds.get()?;
        if !bounds.contains(&position) {
            return None;
        }
        let state = self
            .history
            .as_ref()
            .filter(|history| history.read(cx).active)
            .map(|history| &history.read(cx).terminal)
            .unwrap_or(&self.terminal)
            .read(cx);
        let (cell, padding) = state
            .appearance()
            .clone()
            .with_font_size(state.font_size(cx))
            .measure(window, cx);
        let cell = Geometry::new(bounds, cell, padding, true).cell_at(position);
        let row = state.frame().rows.get(usize::from(cell.row))?;
        let span = row.cells.get(usize::from(cell.column))?;
        crate::terminal_path::token_at(&row.text, span.text.start).map(str::to_owned)
    }

    pub fn menu_items(&self) -> Vec<MenuEntry> {
        let reset = self.reset.clone();
        vec![
            MenuItem::new("reset-terminal-modes", "Reset terminal modes")
                .on_select(move |window, cx| reset(window, cx))
                .into(),
        ]
    }

    pub fn sync_input(&self, task: &crate::daemon::TaskInfo, cx: &mut App) {
        if let Some(input) = &self.wake_input {
            input.update(cx, |input, _| {
                input.sync(task, self.live_output.load(Ordering::Acquire))
            });
        }
    }

    pub fn reveal(&self) {
        let mut tracker = self.measured.get();
        tracker.reveal();
        self.measured.set(tracker);
    }

    pub fn viewport(&self) -> Option<Viewport> {
        self.measured.get().committed.map(|(_, viewport)| viewport)
    }

    pub fn element(&self, id: String, expected: Option<Size<Pixels>>, cx: &App) -> AnyElement {
        let connecting_id = gpui_kit::SharedString::from(format!("connecting-{id}"));
        let menu_id = SharedString::from(format!("terminal-context-{id}"));
        let waiting = !self.output.load(Ordering::Acquire)
            && matches!(
                self.terminal.read(cx).status(),
                TerminalStatus::Starting | TerminalStatus::Live
            );
        let terminal = self
            .history
            .as_ref()
            .filter(|history| history.read(cx).active)
            .map(|history| history.read(cx).terminal.clone())
            .unwrap_or_else(|| self.terminal.clone());
        let pointer_terminal = terminal.clone();
        let menu_terminal = terminal.clone();
        let history = self.history.clone();
        let history_cursor = self.stream_health.clone();
        let terminal_bounds = self.bounds.clone();
        let fit_terminal = self.terminal.clone();
        let fit_control = self.stream_health.clone();
        let passive_base_font = self.passive_base_font.clone();
        let archive_active = self
            .history
            .as_ref()
            .is_some_and(|history| history.read(cx).active);
        let resize = self.resize.clone();
        let measured = self.measured.clone();
        let key_input = self.wake_input.clone();
        let paste_input = self.wake_input.clone();
        let text_input = self.wake_input.clone();
        let text_terminal = terminal.clone();
        let option_terminal = terminal.clone();
        let scroll_terminal = terminal.clone();
        let scroll_pending = self.scroll_pending.clone();
        let scroll_input = self.input.clone();
        let history_notice = self.history.as_ref().and_then(|history| {
            let history = history.read(cx);
            history
                .error
                .clone()
                .or_else(|| history.loading.then(|| "Loading earlier history…".into()))
        });
        let option_as_meta = self.option_as_meta;
        let gpui_cn::terminal::frame::Rgb(r, g, b) = self.terminal.read(cx).colors().background();
        let background = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        // gpui-cn exposes uniform padding. An extra horizontal inset makes the
        // painted grid 9px from the sides and 5px from the top and bottom.
        let inset = px(TERMINAL_PADDING_X - TERMINAL_PADDING_Y);
        // Frozen views have extra banner chrome and cannot ask a live program
        // to redraw while layout catches up. Commit their actual painted bounds
        // after two stable frames rather than waiting on a workspace estimate.
        let expected = expected
            .filter(|_| !self.snapshot)
            .map(|bounds| size(bounds.width - inset * 2., bounds.height));
        let content = crate::menu_bar::terminal_edits(div())
            .id(SharedString::from(format!("terminal-pane-{id}")))
            .relative()
            .bg(gpui_kit::rgb(background))
            .size_full()
            .overflow_hidden()
            .capture_key_down(move |event, window, cx| {
                if let Some(text) =
                    crate::terminal_preferences::option_text(&event.keystroke, option_as_meta)
                {
                    if key_input
                        .as_ref()
                        .is_some_and(|input| input.read(cx).queue.captures())
                    {
                        key_input
                            .as_ref()
                            .unwrap()
                            .update(cx, |input, cx| input.send(text, cx));
                    } else {
                        option_terminal.update(cx, |terminal, cx| terminal.send_text(text, cx));
                    }
                    cx.stop_propagation();
                    return;
                }
                let Some(input) = &key_input else { return };
                if !input.read(cx).queue.captures() {
                    return;
                }
                if input.read(cx).marked.is_some() {
                    cx.stop_propagation();
                    return;
                }
                if let Some(text) = wake_key(&event.keystroke) {
                    input.update(cx, |input, cx| input.send(text, cx));
                    cx.stop_propagation();
                    window.refresh();
                }
            })
            .capture_action(move |_: &gpui_cn::terminal::actions::Paste, window, cx| {
                let Some(input) = &paste_input else { return };
                if !input.read(cx).queue.captures() {
                    return;
                }
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    input.update(cx, |input, cx| input.send(text, cx));
                }
                cx.stop_propagation();
                window.refresh();
            })
            .child(
                div()
                    .absolute()
                    .left(inset)
                    .right(inset)
                    .top_0()
                    .bottom_0()
                    // Register before gpui-cn's capture-phase wheel handler.
                    .child(
                        canvas(
                            |bounds, window, _| {
                                window.insert_hitbox(bounds, HitboxBehavior::Normal)
                            },
                            move |bounds, hitbox, window, _| {
                                window.on_mouse_event(
                                    move |event: &ScrollEvent, phase, window, cx| {
                                        if phase != DispatchPhase::Capture
                                            || !hitbox.should_handle_scroll(window)
                                        {
                                            return;
                                        }
                                        let state = scroll_terminal.read(cx);
                                        let modes = state.frame().modes;
                                        let (cell, padding) = state
                                            .appearance()
                                            .clone()
                                            .with_font_size(state.font_size(cx))
                                            .measure(window, cx);
                                        let delta = match event.delta {
                                            gpui_kit::ScrollDelta::Lines(delta) => delta.y * 3.,
                                            gpui_kit::ScrollDelta::Pixels(delta) => {
                                                f32::from(delta.y / cell.height)
                                            }
                                        };
                                        let rows = wheel_rows(&scroll_pending, delta);
                                        if let Some(history) = &history {
                                            let at_top = state.frame().scroll.offset == 0;
                                            let at_bottom = state.frame().scroll.at_bottom();
                                            if history.update(cx, |history, cx| {
                                                history.scroll(
                                                    rows,
                                                    at_top,
                                                    at_bottom,
                                                    history_cursor.history_before(),
                                                    cx,
                                                )
                                            }) {
                                                cx.stop_propagation();
                                                return;
                                            }
                                        }
                                        let mut modifiers =
                                            gpui_cn::terminal::input::Modifiers::default();
                                        modifiers.shift = event.modifiers.shift;
                                        modifiers.control = event.modifiers.control;
                                        modifiers.alt = event.modifiers.alt;
                                        modifiers.super_key = event.modifiers.platform;
                                        if modes.mouse_reporting {
                                            let geometry =
                                                Geometry::new(bounds, cell, padding, true);
                                            let local = event.position - geometry.origin;
                                            let action = if rows > 0 {
                                                gpui_cn::terminal::input::MouseAction::ScrollUp
                                            } else {
                                                gpui_cn::terminal::input::MouseAction::ScrollDown
                                            };
                                            for _ in 0..rows.unsigned_abs() {
                                                scroll_input.input(
                                                    gpui_cn::terminal::TerminalInput::Mouse(
                                                        gpui_cn::terminal::input::MouseInput::new(
                                                            action,
                                                            f32::from(local.x)
                                                                * window.scale_factor(),
                                                            f32::from(local.y)
                                                                * window.scale_factor(),
                                                        )
                                                        .with_modifiers(modifiers),
                                                    ),
                                                );
                                            }
                                        } else if modes.alternate_screen && modes.alternate_scroll {
                                            for _ in 0..rows.unsigned_abs() {
                                                scroll_input.input(
                                                    gpui_cn::terminal::TerminalInput::Key(
                                                        gpui_cn::terminal::input::KeyInput::new(
                                                            if rows > 0 { "up" } else { "down" },
                                                        )
                                                        .with_modifiers(modifiers),
                                                    ),
                                                );
                                            }
                                        } else if rows != 0 {
                                            scroll_terminal.update(cx, |terminal, cx| {
                                                terminal.scroll(
                                                    gpui_cn::terminal::input::ScrollRequest::Lines(
                                                        -rows,
                                                    ),
                                                    cx,
                                                )
                                            });
                                        }
                                        cx.stop_propagation();
                                    },
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        Terminal::new(gpui_kit::SharedString::from(id), &terminal)
                            .absolute()
                            .size_full(),
                    )
                    .child(
                        canvas(
                            move |bounds, window, cx: &mut App| {
                                terminal_bounds.set(Some(bounds));
                                if let Some(grid) =
                                    fit_control.passive_grid().filter(|_| !archive_active)
                                {
                                    let (base, appearance) = {
                                        let terminal = fit_terminal.read(cx);
                                        let base = passive_base_font
                                            .get()
                                            .unwrap_or_else(|| terminal.font_size(cx));
                                        (base, terminal.appearance().clone().with_font_size(base))
                                    };
                                    passive_base_font.set(Some(base));
                                    let (cell, padding) = appearance.measure(window, cx);
                                    let font =
                                        passive_font_size(base, bounds.size, cell, padding, grid);
                                    fit_terminal.update(cx, |terminal, cx| {
                                        terminal.set_font_size(font, cx)
                                    });
                                } else if let Some(base) = passive_base_font.take() {
                                    fit_terminal.update(cx, |terminal, cx| {
                                        terminal.set_font_size(base, cx)
                                    });
                                }
                                let state = terminal.read(cx);
                                let appearance = state
                                    .appearance()
                                    .clone()
                                    .with_font_size(state.font_size(cx));
                                let (cell, padding) = appearance.measure(window, cx);
                                if let Some(viewport) =
                                    pane_viewport(bounds, cell, padding, window.scale_factor())
                                {
                                    let mut tracker = measured.get();
                                    let result = tracker.measure((bounds.size, viewport), expected);
                                    measured.set(tracker);
                                    match result {
                                        Measurement::Waiting => window.request_animation_frame(),
                                        Measurement::Resize(viewport) => {
                                            let _ = resize.send(viewport);
                                        }
                                        Measurement::Unchanged => {}
                                    }
                                }
                            },
                            move |bounds, _, window, cx| {
                                if let Some(input) = &text_input
                                    && input.read(cx).queue.captures()
                                {
                                    let focus = text_terminal.read(cx).focus_handle().clone();
                                    window.handle_input(
                                        &focus,
                                        gpui_kit::ElementInputHandler::new(bounds, input.clone()),
                                        cx,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
            .when(waiting, |pane| {
                pane.child(
                    div()
                        .id(connecting_id)
                        .role(Role::Label)
                        .aria_label("Connecting to terminal")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .bg(rgb(BACKGROUND))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(MUTED))
                        .text_size(px(SMALL_TEXT))
                        .child("Connecting…"),
                )
            })
            .when_some(self.wake_input.as_ref(), |pane, input| {
                let input = input.clone();
                let scrim = input.read(cx).scrim.clone();
                let output = self.output.clone();
                let live_output = self.live_output.clone();
                pane.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let dimmed = input.read(cx).queue.dimmed(
                                output.load(Ordering::Acquire),
                                live_output.load(Ordering::Acquire),
                            );
                            let mut state = scrim.get();
                            let opacity = state.sample(
                                dimmed,
                                cx.background_executor().now(),
                                cx.reduce_motion(),
                            );
                            scrim.set(state);
                            if state.since.is_some() {
                                window.request_animation_frame();
                            }
                            if opacity > 0. {
                                let mut color = gpui_cn::Theme::global(cx).tokens().scrim;
                                color.a *= SCRIM_STRENGTH * opacity;
                                // Painting without a hitbox preserves terminal interactions.
                                window.paint_quad(gpui_kit::fill(bounds, color));
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            });
        let content = content.when_some(history_notice, |pane, notice| {
            pane.child(
                div()
                    .id("terminal-history-status")
                    .role(Role::Label)
                    .aria_label(notice.clone())
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(MUTED))
                    .bg(rgb(BACKGROUND))
                    .child(notice),
            )
        });
        let reset = self.reset.clone();
        ContextMenu::new(menu_id, &self.menu)
            .size_full()
            .capture_when(move |event, cx| {
                !pointer_terminal.read(cx).frame().modes.mouse_reporting
                    || event.modifiers != gpui_kit::Modifiers::default()
            })
            .items(move |_, cx| terminal_context_items(&menu_terminal, reset.clone(), cx))
            .child(content)
            .into_any_element()
    }
}

pub(crate) struct HistoryView {
    terminal: Entity<TerminalState>,
    peer: gpui_cn::terminal::StreamPeer,
    endpoint: crate::daemon::Endpoint,
    id: String,
    active: bool,
    loading: bool,
    boundary: u64,
    before: u64,
    end: u64,
    has_more: bool,
    pub(crate) error: Option<String>,
}

impl HistoryView {
    pub(crate) fn new(
        endpoint: crate::daemon::Endpoint,
        id: String,
        settings: &crate::terminal_colors::TerminalSettings,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> Self {
        let (source, peer) = gpui_cn::terminal::StreamSource::new();
        let terminal = cx.new(|cx| {
            TerminalState::new(
                gpui_cn::terminal::Engine::new(
                    source,
                    gpui_cn::terminal::EngineOptions::default()
                        .with_respond_to_queries(false)
                        .with_scrollback_lines(Some(200_000)),
                ),
                crate::terminal_preferences::config(settings),
                window,
                cx,
            )
        });
        cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
        Self {
            terminal,
            peer,
            endpoint,
            id,
            active: false,
            loading: false,
            boundary: 0,
            before: 0,
            end: 0,
            has_more: true,
            error: None,
        }
    }

    fn scroll(
        &mut self,
        rows: isize,
        top: bool,
        bottom: bool,
        boundary: Option<u64>,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        if self.loading {
            return true;
        }
        if rows > 0 && top {
            let cursor = if self.active {
                if !self.has_more {
                    return true;
                }
                self.before
            } else {
                let Some(boundary) = boundary.filter(|boundary| *boundary > 0) else {
                    return false;
                };
                self.boundary = boundary;
                boundary
            };
            self.load(cursor, false, cx);
            return true;
        }
        if rows < 0 && bottom && self.active {
            if self.end >= self.boundary {
                self.active = false;
                cx.notify();
            } else {
                self.load(self.end.saturating_add(200).min(self.boundary), true, cx);
            }
            return true;
        }
        false
    }

    fn load(&mut self, before: u64, newer: bool, cx: &mut gpui_kit::Context<Self>) {
        if before == 0 {
            return;
        }
        self.loading = true;
        self.error = None;
        let endpoint = self.endpoint.clone();
        let id = self.id.clone();
        let response = crate::settings::background(move || {
            crate::daemon::terminal_history(&endpoint, &id, before, 200)
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = response.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.loading = false;
                    match result.and_then(|page| validate_history_page(page, before)) {
                        Ok(page) => {
                            view.before = page.before;
                            view.end = page.before + page.lines.len() as u64;
                            view.has_more = page.has_more && page.before > 0;
                            view.active = !page.lines.is_empty();
                            let text = page
                                .lines
                                .iter()
                                .map(|line| {
                                    line.chars()
                                        .filter(|ch| !ch.is_control() || *ch == '\t')
                                        .collect::<String>()
                                })
                                .collect::<Vec<_>>()
                                .join("\r\n");
                            view.peer.output(format!("\x1bc\x1b[?25l{text}").as_bytes());
                            // This source has no PTY. Drop any local key or focus reports.
                            while view.peer.events().try_recv().is_ok() {}
                            if newer {
                                view.terminal.update(cx, |terminal, cx| {
                                    terminal
                                        .scroll(gpui_cn::terminal::input::ScrollRequest::Top, cx)
                                });
                            }
                        }
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

fn validate_history_page(
    page: crate::daemon::HistoryPage,
    requested: u64,
) -> Result<crate::daemon::HistoryPage, String> {
    if page.lines.len() > 200
        || page.before.checked_add(page.lines.len() as u64) != Some(requested)
        || page.has_more && (page.before == 0 || page.lines.is_empty())
    {
        return Err("Retained history changed. Reconnect to read an updated checkpoint.".into());
    }
    Ok(page)
}

#[cfg(test)]
mod paging_tests {
    use super::*;
    use gpui_cn::terminal::{
        Engine, EngineOptions, FrameSink, FrameSource, StartOptions, StreamSource,
    };

    #[test]
    fn passive_font_fits_both_axes_and_keeps_the_users_size_when_space_allows() {
        let base = px(13.);
        let cell = size(px(8.), px(16.));
        let fitted = passive_font_size(base, size(px(320.), px(200.)), cell, px(5.), (80, 40));
        let ratio = fitted / base;
        assert!(cell.width * ratio * 80. + px(10.) <= px(320.));
        assert!(cell.height * ratio * 40. + px(10.) <= px(200.));
        assert_eq!(
            passive_font_size(base, size(px(1440.), px(920.)), cell, px(5.), (80, 40)),
            base
        );
    }

    #[test]
    fn older_pages_cover_every_retained_line_once_and_never_wrap_zero_to_latest() {
        let mut cursor = 450u64;
        let mut pages = Vec::new();
        while cursor > 0 {
            let start = cursor.saturating_sub(200);
            let page = validate_history_page(
                crate::daemon::HistoryPage {
                    lines: (start..cursor).map(|line| format!("line-{line}")).collect(),
                    before: start,
                    has_more: start > 0,
                },
                cursor,
            )
            .unwrap();
            cursor = page.before;
            pages.push(page.lines);
        }
        let lines = pages.into_iter().rev().flatten().collect::<Vec<_>>();
        assert_eq!(
            lines,
            (0..450)
                .map(|line| format!("line-{line}"))
                .collect::<Vec<_>>()
        );
        assert!(
            validate_history_page(
                crate::daemon::HistoryPage {
                    lines: vec!["duplicate".into()],
                    before: 200,
                    has_more: true
                },
                200
            )
            .is_err()
        );
        assert!(
            validate_history_page(
                crate::daemon::HistoryPage {
                    lines: vec![],
                    before: 200,
                    has_more: true
                },
                200
            )
            .is_err()
        );
        assert_eq!(
            hosted_shell_status(Some("closed_when_idle")),
            Some("Closed when idle while disconnected")
        );
        assert_eq!(
            hosted_shell_status(Some("lost_control")),
            Some("Lost control of terminal")
        );
    }

    #[gpui_kit::test]
    fn native_shell_paging_follows_http_cursors_and_returns_to_memory(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::base::Root;
        use gpui_kit::{Context, Render};
        use std::io::{Read, Write};
        struct Harness(Entity<HistoryView>);
        impl Render for Harness {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .child(Terminal::new("archive-fixture", &self.0.read(cx).terminal))
            }
        }
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = crate::daemon::Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            for before in [450u64, 250, 50, 250, 450] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                loop {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                assert!(String::from_utf8(request).unwrap().starts_with(&format!(
                    "GET /api/terminals/run.1/history?before={before}&lines=200 "
                )));
                let start = before.saturating_sub(200);
                let body = serde_json::json!({"before":start,"has_more":start>0,"lines":(start..before).map(|line|format!("line-{line}")).collect::<Vec<_>>()}).to_string();
                write!(
                    socket,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let mut history = None;
        let window = cx.open_window(size(px(640.), px(320.)), |window, cx| {
            let view = cx.new(|cx| {
                HistoryView::new(
                    endpoint,
                    "run.1".into(),
                    &crate::terminal_colors::TerminalSettings::default(),
                    window,
                    cx,
                )
            });
            history = Some(view.clone());
            let harness = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Harness(view)
            });
            Root::new(harness, window, cx)
        });
        let history = history.unwrap();
        for (rows, expected) in [(3, 250), (3, 50), (3, 0), (-3, 50), (-3, 250)] {
            cx.update(|cx| {
                history.update(cx, |view, cx| {
                    assert!(view.scroll(rows, true, true, Some(450), cx));
                })
            });
            let deadline = crate::test_wait::deadline();
            loop {
                cx.run_until_parked();
                if cx.update(|cx| !history.read(cx).loading) {
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            cx.update(|cx| {
                let view = history.read(cx);
                assert!(view.error.is_none(), "{:?}", view.error);
                assert_eq!(view.before, expected);
                assert!(view.active);
            });
        }
        cx.update(|cx| {
            history.update(cx, |view, cx| {
                assert!(view.scroll(-3, false, true, Some(450), cx));
                assert!(!view.active);
                assert!(!view.scroll(3, true, false, None, cx));
            })
        });
        server.join().unwrap();
        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
    }

    #[test]
    fn passive_fit_keeps_the_canonical_engine_grid_and_later_reveals_clipped_rows() {
        let control = StreamLiveness::default();
        control.set_passive_grid(Some((12, 6)));
        let (source, peer) = StreamSource::new();
        let source = PassiveSource::new(
            Engine::new(
                source,
                EngineOptions::default().with_respond_to_queries(false),
            ),
            control.clone(),
        );
        let (sink, _) = FrameSink::new();
        let small = Viewport::new(8, 3, 8, 16).unwrap();
        let handle = Box::new(source)
            .start(sink.clone(), StartOptions::default().with_viewport(small))
            .unwrap();
        peer.output(b"\x1b[1;1Hfirst\x1b[6;1Hlast");
        crate::test_wait::until("small passive frame", || {
            handle.request_frame();
            sink.take().filter(|snapshot| {
                snapshot.frame.text().contains("first") && snapshot.frame.viewport == small
            })
        });
        let full = Viewport::new(12, 6, 8, 16).unwrap();
        handle.resize(full);
        crate::test_wait::until("canonical bottom row", || {
            handle.request_frame();
            sink.take()
                .filter(|snapshot| snapshot.frame.text().contains("last"))
        });
        while let Ok(event) = peer.events().try_recv() {
            assert!(
                !matches!(event, gpui_cn::terminal::StreamEvent::Resize(view) if view.columns() != 12 || view.rows() != 6)
            );
        }
        handle.close();
    }

    #[test]
    fn dropping_passive_handle_closes_underlying_engine() {
        let control = StreamLiveness::default();
        let (source, peer) = StreamSource::new();
        let source = PassiveSource::new(
            Engine::new(
                source,
                EngineOptions::default().with_respond_to_queries(false),
            ),
            control,
        );
        let (sink, _) = FrameSink::new();
        let handle = Box::new(source)
            .start(sink, StartOptions::default())
            .unwrap();
        drop(handle);
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut saw_closed = false;
        while Instant::now() < deadline {
            while let Ok(event) = peer.events().try_recv() {
                if matches!(event, gpui_cn::terminal::StreamEvent::Closed) {
                    saw_closed = true;
                }
            }
            if saw_closed {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            saw_closed,
            "dropping PassiveHandle leaked the underlying Engine without emitting StreamEvent::Closed"
        );
    }
}

pub(crate) fn hosted_shell_status(status: Option<&str>) -> Option<&'static str> {
    match status {
        Some("closed_when_idle") => Some("Closed when idle while disconnected"),
        Some("lost_control") => Some("Lost control of terminal"),
        _ => None,
    }
}

fn passive_font_size(
    base: Pixels,
    bounds: Size<Pixels>,
    cell: Size<Pixels>,
    padding: Pixels,
    (cols, rows): (u16, u16),
) -> Pixels {
    let width = (bounds.width - padding * 2.).max(px(1.)) / (cell.width * f32::from(cols.max(1)));
    let height =
        (bounds.height - padding * 2.).max(px(1.)) / (cell.height * f32::from(rows.max(1)));
    (base * (width.min(height) * 0.98).min(1.)).max(px(1.))
}

fn wheel_rows(pending: &Cell<f32>, delta: f32) -> isize {
    if !delta.is_finite() {
        return 0;
    }
    let previous = pending.get();
    let total = if previous.signum() != delta.signum() {
        delta
    } else {
        previous + delta
    };
    let rows = total.trunc();
    pending.set(total - rows);
    rows.clamp(-64., 64.) as isize
}

fn terminal_context_items(
    terminal: &Entity<TerminalState>,
    reset: Rc<dyn Fn(&mut Window, &mut App)>,
    cx: &App,
) -> Vec<MenuEntry> {
    let copy = terminal.clone();
    let select_all = terminal.clone();
    vec![
        MenuItem::new("terminal-copy", "Copy")
            .disabled(!terminal.read(cx).has_selection())
            .on_select(move |_, cx| copy.update(cx, |terminal, cx| terminal.copy(cx)))
            .into(),
        MenuItem::new("terminal-select-all", "Select All")
            .on_select(move |_, cx| select_all.update(cx, |terminal, cx| terminal.select_all(cx)))
            .into(),
        MenuEntry::Separator,
        MenuItem::new("reset-terminal-modes", "Reset terminal modes")
            .on_select(move |window, cx| reset(window, cx))
            .into(),
    ]
}

pub fn reconnect_agent(
    status: &TerminalStatus,
    running: bool,
    hibernated: bool,
    snapshot: bool,
) -> bool {
    // A frozen socket may end after delivering its screen. Replacing that
    // engine on every state poll discards the saved frame and starts blank.
    match status {
        TerminalStatus::Exited(_) => running || (hibernated && !snapshot),
        TerminalStatus::Failed(_) => running || hibernated,
        _ => false,
    }
}

pub fn reconnect_shell(status: &TerminalStatus, listed: bool) -> bool {
    listed
        && matches!(
            status,
            TerminalStatus::Exited(_) | TerminalStatus::Failed(_)
        )
}

pub fn shell_status(status: Option<&TerminalStatus>, exited: bool) -> Option<&'static str> {
    if exited {
        Some("Shell ended")
    } else if status.is_some_and(|status| reconnect_shell(status, true)) {
        Some("Shell disconnected")
    } else {
        None
    }
}

fn pane_viewport(
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    padding: Pixels,
    scale: f32,
) -> Option<Viewport> {
    if bounds.size.width <= padding * 2. || bounds.size.height <= padding * 2. {
        return None;
    }
    let geometry = Geometry::new(bounds, cell, padding, true);
    Viewport::new(
        geometry.columns,
        geometry.rows,
        (f32::from(cell.width) * scale).round().max(1.) as u32,
        (f32::from(cell.height) * scale).round().max(1.) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::{Measurement, ResizeTracker, pane_viewport, reconnect_agent};
    use gpui_cn::terminal::{ExitStatus, Geometry, TerminalStatus};
    use gpui_kit::{Bounds, point, px, size};
    use std::time::{Duration, Instant};

    #[test]
    fn quiet_streams_stay_connected_and_undelivered_output_expires_after_three_seconds() {
        let stream = super::StreamLiveness::default();
        let start = Instant::now();
        assert_eq!(
            stream.observe(None, start + Duration::from_secs(3600)),
            None
        );
        stream.delivered();
        assert_eq!(
            stream.observe(Some(100), start + Duration::from_secs(3600)),
            None
        );
        assert_eq!(stream.observe(Some(101), start), None);
        assert_eq!(
            stream.observe(Some(102), start + Duration::from_millis(2999)),
            None
        );
        assert!(!stream.should_reconnect(start + Duration::from_millis(2999)));
        assert_eq!(
            stream.observe(Some(103), start + Duration::from_secs(3)),
            Some("Terminal output delayed")
        );
        assert!(stream.should_reconnect(start + Duration::from_secs(3)));
        stream.delivered();
        assert_eq!(
            stream.observe(Some(103), start + Duration::from_secs(4)),
            None
        );
        assert!(!stream.should_reconnect(start + Duration::from_secs(4)));
    }

    #[test]
    fn daemon_clock_skew_does_not_stale_a_quiet_or_delivering_stream() {
        let start = Instant::now();
        for remote_time in [1, u64::MAX - 100] {
            let stream = super::StreamLiveness::default();
            stream.delivered();
            assert_eq!(stream.observe(Some(remote_time), start), None);
            assert_eq!(
                stream.observe(Some(remote_time), start + Duration::from_secs(3600)),
                None
            );
            stream.delivered();
            assert_eq!(
                stream.observe(Some(remote_time + 1), start + Duration::from_secs(3601)),
                None
            );
            assert_eq!(
                stream.observe(Some(remote_time + 1), start + Duration::from_secs(7200)),
                None
            );
            let missing = start + Duration::from_secs(7201);
            assert_eq!(stream.observe(Some(remote_time + 2), missing), None);
            assert_eq!(
                stream.observe(Some(remote_time + 3), missing + Duration::from_millis(2999)),
                None
            );
            assert_eq!(
                stream.observe(Some(remote_time + 3), missing + Duration::from_secs(3)),
                Some("Terminal output delayed")
            );
            assert!(stream.should_reconnect(missing + Duration::from_secs(3)));
        }
    }

    #[test]
    fn unexpected_closes_reconnect_immediately_and_retry_notice_lasts_until_delivery() {
        let stream = super::StreamLiveness::default();
        let now = Instant::now();
        stream.closed();
        assert_eq!(stream.observe(None, now), Some("Terminal stream closed"));
        assert!(stream.should_reconnect(now));
        let retry = super::StreamLiveness::default();
        retry.retrying("Terminal stream closed", now);
        assert_eq!(retry.observe(None, now), Some("Terminal stream closed"));
        retry.closed();
        assert!(!retry.should_reconnect(now + Duration::from_millis(2999)));
        assert!(retry.should_reconnect(now + Duration::from_secs(3)));
        let recovered = super::StreamLiveness::default();
        recovered.retrying("Terminal stream closed", now);
        recovered.delivered();
        assert_eq!(recovered.observe(Some(10), now), None);
        assert!(!recovered.should_reconnect(now));
        stream.app_closed();
        assert_eq!(stream.observe(Some(100), now), None);
        assert!(!stream.should_reconnect(now));
    }

    #[test]
    fn watchdog_keeps_deliveries_for_the_next_poll_and_fresh_polls_consume_them() {
        let stream = super::StreamLiveness::default();
        let start = Instant::now();
        stream.delivered();
        assert_eq!(stream.observe(Some(100), start), None);
        stream.delivered();
        assert_eq!(stream.current(start + Duration::from_millis(250)), None);
        assert_eq!(
            stream.observe(Some(101), start + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            stream.observe(Some(102), start + Duration::from_secs(2)),
            None
        );
        assert_eq!(
            stream.current(start + Duration::from_secs(5)),
            Some("Terminal output delayed")
        );
        stream.delivered();
        assert_eq!(
            stream.observe(Some(102), start + Duration::from_secs(6)),
            None
        );
        assert_eq!(
            stream.observe(Some(103), start + Duration::from_secs(7)),
            None
        );
        assert_eq!(
            stream.current(start + Duration::from_secs(10)),
            Some("Terminal output delayed")
        );
    }
    #[test]
    fn split_and_resize_commit_each_visible_grid_and_leave_hidden_tabs_unchanged() {
        use crate::panes::{Layout, Rect, Tab, Zone};
        let a = Tab {
            workspace: "a".into(),
            id: "a".into(),
        };
        let b = Tab {
            workspace: "b".into(),
            id: "b".into(),
        };
        let mut layout = Layout::default();
        layout.show(a);
        layout.show(b.clone());
        layout.move_tab(&b, 1, Zone::Right);
        let mut trackers = [ResizeTracker::default(); 3];
        for ratio in [0.5, 0.3] {
            let split = match &layout.tree {
                crate::panes::Tree::Split { id, .. } => *id,
                _ => unreachable!(),
            };
            layout.tree.set_ratio(split, ratio);
            for (index, (_, rect)) in layout
                .tree
                .rectangles(
                    Rect {
                        width: 1001.,
                        height: 600.,
                        ..Default::default()
                    },
                    (178., 138.),
                )
                .iter()
                .enumerate()
            {
                let bounds = Bounds::new(
                    point(px(rect.x + 4.), px(rect.y + 32.)),
                    size(px(rect.width - 8.), px(rect.height - 32.)),
                );
                let viewport = pane_viewport(bounds, size(px(8.), px(16.)), px(5.), 2.).unwrap();
                let painted = Geometry::new(bounds, size(px(8.), px(16.)), px(5.), true);
                assert_eq!(
                    (viewport.columns(), viewport.rows()),
                    (painted.columns, painted.rows)
                );
                let sample = (bounds.size, viewport);
                let first = trackers[index].measure(sample, Some(bounds.size));
                assert!(matches!(
                    first,
                    Measurement::Resize(_) | Measurement::Waiting
                ));
                if first == Measurement::Waiting {
                    assert_eq!(
                        trackers[index].measure(sample, Some(bounds.size)),
                        Measurement::Resize(viewport)
                    );
                }
                assert_eq!(trackers[index].committed, Some(sample));
            }
            assert!(trackers[2].committed.is_none());
        }
        assert_ne!(
            trackers[0].committed.unwrap().1.columns(),
            trackers[1].committed.unwrap().1.columns()
        );
    }

    #[test]
    fn larger_font_and_line_height_resize_the_grid_without_changing_pane_bounds() {
        let bounds = Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(810.), px(410.)),
        };
        let small = pane_viewport(bounds, size(px(8.), px(16.)), px(5.), 1.).unwrap();
        let large = pane_viewport(bounds, size(px(12.), px(24.)), px(5.), 1.).unwrap();
        let mut tracker = ResizeTracker::default();
        tracker.measure((bounds.size, small), None);
        assert_eq!(
            tracker.measure((bounds.size, small), None),
            Measurement::Resize(small)
        );
        assert_eq!(
            tracker.measure((bounds.size, large), None),
            Measurement::Waiting
        );
        assert_eq!(
            tracker.measure((bounds.size, large), None),
            Measurement::Resize(large)
        );
        assert!(large.columns() < small.columns());
        assert!(large.rows() < small.rows());
    }

    #[test]
    fn closed_snapshot_is_retained_across_polls_until_wake() {
        let closed = TerminalStatus::Exited(ExitStatus::new(Some(0), None::<String>));
        assert!(reconnect_agent(&closed, false, true, false));
        for _ in 0..5 {
            assert!(!reconnect_agent(&closed, false, true, true));
        }
        assert!(reconnect_agent(&closed, true, false, true));
        assert!(!reconnect_agent(&TerminalStatus::Live, true, false, true));
        assert!(reconnect_agent(
            &TerminalStatus::Failed("connection failed".into()),
            false,
            true,
            true
        ));
    }

    #[test]
    fn shell_connection_failure_is_distinct_from_an_ended_process() {
        let failed = TerminalStatus::Failed("disconnected".into());
        let exited = TerminalStatus::Exited(ExitStatus::new(Some(0), None::<String>));
        for status in [&failed, &exited] {
            assert!(super::reconnect_shell(status, true));
            assert!(!super::reconnect_shell(status, false));
            assert_eq!(
                super::shell_status(Some(status), false),
                Some("Shell disconnected")
            );
            assert_eq!(super::shell_status(Some(status), true), Some("Shell ended"));
        }
        assert_eq!(
            super::shell_status(Some(&TerminalStatus::Live), false),
            None
        );
        assert_eq!(super::shell_status(None, true), Some("Shell ended"));
    }

    #[test]
    fn frozen_screen_commits_its_measured_surface_below_the_banner() {
        let bounds = Bounds::new(point(px(0.), px(28.)), size(px(790.), px(772.)));
        let layout = (
            bounds.size,
            pane_viewport(bounds, size(px(8.), px(16.)), px(5.), 2.).unwrap(),
        );
        let mut tracker = ResizeTracker::default();
        assert_eq!(tracker.measure(layout, None), Measurement::Waiting);
        assert_eq!(tracker.measure(layout, None), Measurement::Resize(layout.1));
        assert_eq!(tracker.measure(layout, None), Measurement::Unchanged);
        assert_eq!(layout.1.rows(), 47);
    }

    #[test]
    fn pane_sizes_match_the_painters_grid_after_dock_toggles_and_window_resizes() {
        let cell = size(px(8.), px(17.5));
        let padding = px(5.);
        let mut columns = Vec::new();
        for (width, height) in [(788., 800.), (1055., 800.), (788., 800.), (740., 620.)] {
            let bounds = Bounds::new(point(px(4.), px(0.)), size(px(width - 8.), px(height)));
            let viewport = pane_viewport(bounds, cell, padding, 2.).unwrap();
            let painted = Geometry::new(bounds, cell, padding, true);
            assert_eq!(viewport.columns(), painted.columns);
            assert_eq!(viewport.rows(), painted.rows);
            let spare = width - f32::from(cell.width) * f32::from(viewport.columns()) - 18.;
            assert!((0. ..8.).contains(&spare));
            columns.push(viewport.columns());
        }
        assert_eq!(columns, [96, 129, 96, 90]);
    }

    #[test]
    fn scale_changes_physical_cell_size_without_changing_logical_rows_or_columns() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(808.), px(408.)));
        let viewport = |scale| pane_viewport(bounds, size(px(8.), px(16.)), px(4.), scale).unwrap();
        assert_eq!((viewport(1.).columns(), viewport(1.).rows()), (100, 25));
        assert_eq!(viewport(1.).columns(), viewport(2.).columns());
        assert_ne!(viewport(1.), viewport(2.));
    }

    #[test]
    fn hiding_and_restoring_a_dock_emit_one_resize_after_layout_settles() {
        let layout = |width| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(600.)));
            (
                bounds.size,
                pane_viewport(bounds, size(px(8.), px(16.)), px(5.), 2.).unwrap(),
            )
        };
        let old = layout(780.);
        let wide = layout(1047.);
        let mut tracker = ResizeTracker::default();
        assert_eq!(
            tracker.measure(old, Some(old.0)),
            Measurement::Resize(old.1)
        );
        assert_eq!(tracker.measure(old, Some(old.0)), Measurement::Unchanged);
        // The first paint after hiding Projects may still report the old bounds.
        assert_eq!(tracker.measure(old, Some(wide.0)), Measurement::Waiting);
        assert_eq!(tracker.measure(wide, Some(wide.0)), Measurement::Waiting);
        assert_eq!(
            tracker.measure(wide, Some(wide.0)),
            Measurement::Resize(wide.1)
        );
        for _ in 0..120 {
            assert_eq!(tracker.measure(wide, Some(wide.0)), Measurement::Unchanged);
        }
        assert_eq!(tracker.measure(old, Some(old.0)), Measurement::Waiting);
        assert_eq!(
            tracker.measure(old, Some(old.0)),
            Measurement::Resize(old.1)
        );
        assert_eq!(tracker.measure(old, Some(old.0)), Measurement::Unchanged);
    }

    #[test]
    fn intermediate_layouts_are_not_sent() {
        let layout = |width| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(600.)));
            (
                bounds.size,
                pane_viewport(bounds, size(px(8.), px(16.)), px(5.), 1.).unwrap(),
            )
        };
        let mut tracker = ResizeTracker::default();
        assert_eq!(tracker.measure(layout(700.), None), Measurement::Waiting);
        assert_eq!(tracker.measure(layout(720.), None), Measurement::Waiting);
        assert_eq!(tracker.measure(layout(750.), None), Measurement::Waiting);
        assert_eq!(
            tracker.measure(layout(750.), None),
            Measurement::Resize(layout(750.).1)
        );
    }

    #[test]
    fn reselecting_a_cached_session_at_its_previous_size_sends_no_resize() {
        let layout = |width| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(600.)));
            (
                bounds.size,
                pane_viewport(bounds, size(px(8.), px(16.)), px(5.), 1.).unwrap(),
            )
        };
        let cached = layout(780.);
        let transient = layout(700.);
        let mut tracker = ResizeTracker::default();
        assert_eq!(
            tracker.measure(cached, Some(cached.0)),
            Measurement::Resize(cached.1)
        );
        assert_eq!(
            tracker.measure(cached, Some(cached.0)),
            Measurement::Unchanged
        );
        for _ in 0..3 {
            tracker.measure(transient, None);
            tracker.reveal();
            assert_eq!(
                tracker.measure(transient, Some(cached.0)),
                Measurement::Waiting
            );
            for _ in 0..5 {
                assert_eq!(
                    tracker.measure(cached, Some(cached.0)),
                    Measurement::Unchanged
                );
            }
        }
        let changed = layout(1047.);
        tracker.reveal();
        assert_eq!(
            tracker.measure(changed, Some(changed.0)),
            Measurement::Waiting
        );
        assert_eq!(
            tracker.measure(changed, Some(changed.0)),
            Measurement::Resize(changed.1)
        );
        assert_eq!(
            tracker.measure(changed, Some(changed.0)),
            Measurement::Unchanged
        );
    }
}

/// One ordered HTTP lane survives the snapshot-to-live terminal replacement.
#[derive(Default)]
struct WakeQueue {
    pending: std::collections::VecDeque<String>,
    bytes: usize,
    sending: bool,
    waking: bool,
    frozen: bool,
    paused: bool,
    exited: bool,
    saved_screen: Option<bool>,
    allowed: bool,
    settled: bool,
    error: Option<String>,
}
impl WakeQueue {
    fn dimmed(&self, saved_output: bool, live_output: bool) -> bool {
        self.frozen || self.paused || (self.waking && !live_output) || (self.exited && saved_output)
    }

    fn captures(&self) -> bool {
        self.settled || self.frozen || self.waking || self.sending
    }
    fn push(&mut self, text: String) -> bool {
        if self.settled || !self.allowed || text.is_empty() {
            return false;
        }
        if self.bytes + text.len() > 4096 {
            self.error = Some("Wake input queue is full (4 KB)".into());
            return false;
        }
        self.bytes += text.len();
        self.pending.push_back(text);
        self.waking = true;
        self.error = None;
        !self.sending
    }
    fn take(&mut self) -> Option<String> {
        let text = self.pending.pop_front()?;
        self.sending = true;
        Some(text)
    }
    fn complete(&mut self, count: usize, result: Result<(), String>) {
        self.bytes = self.bytes.saturating_sub(count);
        self.sending = false;
        if let Err(error) = result {
            // A lost response may already have delivered input. Never retry it.
            self.pending.clear();
            self.bytes = 0;
            self.waking = false;
            self.error = Some(error);
        }
    }
    fn sync(&mut self, task: &crate::daemon::TaskInfo, live: bool) {
        self.settled = task.settled;
        if self.frozen && task.agent_running() && !live {
            self.waking = true;
        }
        self.allowed = task.can_wake() || self.waking;
        self.frozen = task.status == "hibernated";
        self.paused = task.paused;
        self.exited = task.status == "exited" || task.exit_code.is_some();
        self.saved_screen = task.saved_screen;
        if self.settled {
            self.pending.clear();
            self.bytes = 0;
            self.waking = false;
            self.error = None;
        } else if !self.frozen && live && !self.sending && self.pending.is_empty() {
            self.waking = false;
            self.error = None;
        }
    }
}

pub struct WakeInput {
    endpoint: crate::daemon::Endpoint,
    task: String,
    queue: WakeQueue,
    marked: Option<String>,
    // WakeInput survives replacement of the saved-screen terminal engine.
    scrim: Rc<Cell<TerminalScrim>>,
}
impl WakeInput {
    pub fn new(endpoint: crate::daemon::Endpoint, task: String) -> Self {
        Self {
            endpoint,
            task,
            queue: WakeQueue::default(),
            marked: None,
            scrim: Rc::default(),
        }
    }
    pub fn sync(&mut self, task: &crate::daemon::TaskInfo, live: bool) {
        self.queue.sync(task, live);
    }
    pub fn banner(&self) -> String {
        if let Some(error) = &self.queue.error {
            return error.clone();
        }
        if self.queue.waking {
            "Waking…"
        } else if self.queue.paused {
            "Paused · type to resume"
        } else if self.queue.saved_screen == Some(false) {
            "No saved screen. Type to resume."
        } else if self.queue.allowed && !self.queue.settled {
            "Hibernated · type to resume"
        } else {
            "Hibernated"
        }
        .into()
    }
    pub fn waking(&self) -> bool {
        self.queue.waking
    }
    pub fn banner_visible(&self) -> bool {
        !self.queue.settled && (self.queue.waking || self.queue.error.is_some())
    }
    fn send(&mut self, text: String, cx: &mut gpui_kit::Context<Self>) {
        if !self.queue.push(text) {
            cx.notify();
            return;
        }
        let Some(text) = self.queue.take() else {
            return;
        };
        let endpoint = self.endpoint.clone();
        let task = self.task.clone();
        cx.spawn(async move |view, cx| {
            let mut next = Some(text);
            while let Some(text) = next {
                let count = text.len();
                let updates = crate::daemon::input(endpoint.clone(), task.clone(), text);
                let result = updates
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("Input request ended without a response".into()));
                next = view
                    .update(cx, |view, cx| {
                        view.queue.complete(count, result);
                        let next = view.queue.take();
                        cx.notify();
                        next
                    })
                    .ok()
                    .flatten();
            }
        })
        .detach();
        cx.notify();
    }
}

fn wake_key(key: &gpui_kit::Keystroke) -> Option<String> {
    if key.modifiers.platform {
        return None;
    }
    let text = if key.modifiers.control {
        let key = key.key.as_bytes();
        if key.len() == 1 && (b'@'..=b'_').contains(&key[0].to_ascii_uppercase()) {
            char::from(key[0].to_ascii_uppercase() & 0x1f).to_string()
        } else {
            return None;
        }
    } else {
        match key.key.as_str() {
            "enter" => "\r".into(),
            "tab" => "\t".into(),
            "backspace" => "\x7f".into(),
            "escape" => "\x1b".into(),
            "left" => "\x1b[D".into(),
            "right" => "\x1b[C".into(),
            "up" => "\x1b[A".into(),
            "down" => "\x1b[B".into(),
            "home" => "\x1b[H".into(),
            "end" => "\x1b[F".into(),
            "delete" => "\x1b[3~".into(),
            "space" => " ".into(),
            _ => key
                .key_char
                .clone()
                .or_else(|| (key.key.chars().count() == 1).then(|| key.key.clone()))?,
        }
    };
    Some(if key.modifiers.alt {
        format!("\x1b{text}")
    } else {
        text
    })
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    #[test]
    fn scrim_fades_both_ways_without_restarting_on_rerender_and_snaps_for_reduced_motion() {
        let mut scrim = TerminalScrim::default();
        let now = Instant::now();
        assert_eq!(scrim.sample(false, now, false), 0.);
        assert_eq!(scrim.sample(true, now, false), 0.);
        assert_eq!(scrim.sample(true, now + SCRIM_FADE / 2, false), 0.5);
        assert_eq!(scrim.sample(true, now + SCRIM_FADE, false), 1.);
        assert!(scrim.since.is_none());
        assert_eq!(scrim.sample(false, now + SCRIM_FADE, false), 1.);
        assert_eq!(scrim.sample(false, now + SCRIM_FADE * 3 / 2, false), 0.5);
        assert_eq!(scrim.sample(false, now + SCRIM_FADE * 2, false), 0.);
        assert!(scrim.since.is_none());
        assert_eq!(scrim.sample(true, now + SCRIM_FADE * 2, true), 1.);
        assert!(scrim.since.is_none());
        assert_eq!(TerminalScrim::default().sample(true, now, false), 1.);
    }

    #[test]
    fn scrim_reverses_from_its_current_opacity() {
        let mut scrim = TerminalScrim::default();
        let now = Instant::now();
        scrim.sample(false, now, false);
        scrim.sample(true, now, false);
        assert_eq!(scrim.sample(false, now + SCRIM_FADE / 2, false), 0.5);
        assert_eq!(scrim.sample(false, now + SCRIM_FADE, false), 0.25);
    }

    #[test]
    fn exited_without_output_is_not_dimmed() {
        let mut queue = WakeQueue::default();
        let task = crate::daemon::TaskInfo {
            status: "exited".into(),
            ..Default::default()
        };
        queue.sync(&task, false);
        assert!(!queue.dimmed(false, false));
        assert!(queue.dimmed(true, false));
    }

    fn hibernated() -> crate::daemon::TaskInfo {
        crate::daemon::TaskInfo {
            status: "hibernated".into(),
            session: Some(crate::daemon::AgentSession {
                agent: "claude".into(),
                id: "session".into(),
            }),
            ..Default::default()
        }
    }
    #[test]
    fn missing_saved_screen_has_a_resumable_placeholder_and_pause_is_distinct() {
        let mut input = WakeInput::new(
            crate::daemon::Endpoint::parse("http://localhost:7420").unwrap(),
            "t1".into(),
        );
        let mut task = hibernated();
        task.saved_screen = Some(false);
        input.sync(&task, false);
        assert_eq!(input.banner(), "No saved screen. Type to resume.");
        assert!(input.queue.captures() && input.queue.allowed);
        task.paused = true;
        input.sync(&task, true);
        assert_eq!(input.banner(), "Paused · type to resume");
        task.settled = true;
        input.sync(&task, true);
        assert!(!input.queue.push("a".into()));
    }
    #[test]
    fn keys_and_paste_keep_one_ordered_lane_until_live_attachment() {
        let mut queue = WakeQueue::default();
        let mut task = hibernated();
        queue.sync(&task, false);
        assert!(queue.captures());
        assert!(queue.push("a".into()));
        assert_eq!(queue.take().as_deref(), Some("a"));
        assert!(!queue.push("pasted 日本語\n".into()));
        assert!(!queue.push("\r".into()));
        task.status = "starting".into();
        queue.sync(&task, true);
        assert!(queue.captures());
        queue.complete(1, Ok(()));
        let paste = queue.take().unwrap();
        assert_eq!(paste, "pasted 日本語\n");
        queue.complete(paste.len(), Ok(()));
        assert_eq!(queue.take().as_deref(), Some("\r"));
        queue.complete(1, Ok(()));
        queue.sync(&task, false);
        assert!(queue.captures());
        queue.sync(&task, true);
        assert!(!queue.captures());
    }
    #[test]
    fn settled_unknown_sessions_and_overflow_never_start_requests_and_errors_do_not_retry() {
        let mut queue = WakeQueue::default();
        let mut task = hibernated();
        task.settled = true;
        queue.sync(&task, false);
        assert!(!queue.push("no".into()));
        assert!(queue.take().is_none());
        task.settled = false;
        task.session = None;
        queue.sync(&task, false);
        assert!(!queue.push("no session".into()));
        task = hibernated();
        queue.sync(&task, false);
        assert!(!queue.push("x".repeat(4097)));
        assert!(queue.error.as_ref().unwrap().contains("4 KB"));
        assert!(queue.push("a".into()));
        queue.take();
        assert!(!queue.push("b".into()));
        queue.complete(1, Err("409: task is settled".into()));
        assert_eq!(queue.error.as_deref(), Some("409: task is settled"));
        assert!(queue.take().is_none());
        assert!(!queue.waking);
    }
    #[test]
    fn frozen_keys_preserve_text_and_terminal_controls_but_leave_app_shortcuts() {
        let key = |text| wake_key(&gpui_kit::Keystroke::parse(text).unwrap());
        assert_eq!(key("a").as_deref(), Some("a"));
        assert_eq!(key("enter").as_deref(), Some("\r"));
        assert_eq!(key("ctrl-c").as_deref(), Some("\x03"));
        assert_eq!(key("left").as_deref(), Some("\x1b[D"));
        assert!(key("cmd-t").is_none());
        assert!(key("cmd-c").is_none());
        assert!(key("cmd-a").is_none());
        assert!(key("shift").is_none());
    }
}

impl gpui_kit::EntityInputHandler for WakeInput {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> Option<String> {
        let text: Vec<_> = self
            .marked
            .as_deref()
            .unwrap_or("")
            .encode_utf16()
            .collect();
        let start = range.start.min(text.len());
        let end = range.end.max(start).min(text.len());
        if range != (start..end) {
            *adjusted = Some(start..end);
        }
        Some(String::from_utf16_lossy(&text[start..end]))
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> Option<gpui_kit::UTF16Selection> {
        let length = self.marked.as_deref().unwrap_or("").encode_utf16().count();
        Some(gpui_kit::UTF16Selection {
            range: length..length,
            reversed: false,
        })
    }
    fn marked_text_range(
        &self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.marked.as_ref().map(|s| 0..s.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Self>) {
        self.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.marked = None;
        self.send(text.to_string(), cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: gpui_kit::Point<Pixels>,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> Option<usize> {
        None
    }
}
