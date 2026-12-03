use super::*;
use crate::memory_model::{Change, Index, Note, Search, Write};
use gpui_cn::{Input, InputEvent, InputState, Textarea, TextareaState};

pub(crate) struct OpenNote {
    pub(crate) note: Option<Note>,
    pub(crate) user: bool,
}
pub(crate) struct Saved(pub(crate) Note);
pub(crate) struct Closed;

pub(crate) struct Memory {
    pub notes: Vec<Note>,
    pub(crate) user: bool,
    pub(crate) query: Entity<InputState>,
    area: Option<String>,
    scroll: ScrollHandle,
    error: Option<String>,
    loading: bool,
}
impl EventEmitter<OpenNote> for Memory {}

impl Memory {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search memory…"));
        cx.subscribe(&query, |view, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                view.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        })
        .detach();
        Self {
            notes: Vec::new(),
            user: false,
            query,
            area: None,
            scroll: ScrollHandle::new(),
            error: None,
            loading: true,
        }
    }

    pub fn replace(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
        self.notes = notes;
        self.loading = false;
        self.error = None;
        cx.notify();
    }

    pub fn disconnected(&mut self, error: String, cx: &mut Context<Self>) {
        self.loading = false;
        self.error = Some(error);
        cx.notify();
    }

    pub(crate) fn loading(&mut self, cx: &mut Context<Self>) {
        self.notes.clear();
        self.loading = true;
        self.error = None;
        cx.notify();
    }

    pub fn count(&self, area: &str) -> usize {
        self.notes
            .iter()
            .filter(|note| note.status == "active" && note.scope == "project" && note.area == area)
            .count()
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn filter_area(
        &mut self,
        area: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query
            .update(cx, |input, cx| input.set_value(area.clone(), window, cx));
        self.area = Some(area);
        cx.notify();
    }

    fn rows(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let query = self.query.read(cx).value().to_string();
        let area = self.area.clone().filter(|area| *area == query);
        let notes = Index::build(self.notes.clone()).search(&Search {
            query: if area.is_some() { String::new() } else { query },
            area,
            scope: if self.user { "user" } else { "project" }.into(),
            ..Default::default()
        });
        let mut areas = std::collections::BTreeMap::<String, Vec<Note>>::new();
        for note in notes {
            areas.entry(note.area.clone()).or_default().push(note);
        }
        let mut list = div()
            .id("memory-note-list")
            .flex()
            .flex_col()
            .px(px(SPACE_1));
        if areas.is_empty() {
            let message = if self.loading {
                "Loading memory…"
            } else if self.query.read(cx).value().is_empty() {
                "No notes yet"
            } else {
                "No matching notes"
            };
            list = list.child(
                empty(message)
                    .id("memory-empty")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(message),
            );
        }
        for (area, notes) in areas {
            list = list.child(
                div()
                    .py(px(SPACE_2))
                    .px(px(SPACE_1))
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(MUTED))
                    .child(area),
            );
            for note in notes {
                let metadata = format!(
                    "{} · {} · {} · {}",
                    note.kind,
                    note.area,
                    note.author,
                    crate::relative_time::relative(
                        Some(note.updated),
                        crate::workspace_report::now_ms()
                    )
                );
                let label = format!(
                    "{}, {metadata}",
                    crate::short_text::clip(&note.title, crate::short_text::Limit::Row)
                );
                list = list.child(
                    Button::new(SharedString::from(format!("memory-note-{}", note.id)))
                        .ghost()
                        .w_full()
                        .h(px(ROW * 2.))
                        .justify_start()
                        .accessibility_label(label)
                        .child(
                            div()
                                .min_w_0()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(px(SPACE_1))
                                .child(div().w_full().text_ellipsis().text_size(px(UI_TEXT)).child(
                                    crate::short_text::clip(
                                        &note.title,
                                        crate::short_text::Limit::Row,
                                    ),
                                ))
                                .child(
                                    div()
                                        .w_full()
                                        .text_ellipsis()
                                        .text_size(px(DETAIL_TEXT))
                                        .text_color(rgb(MUTED))
                                        .child(metadata),
                                ),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.emit(OpenNote {
                                note: Some(note.clone()),
                                user: view.user,
                            })
                        })),
                );
            }
        }
        list
    }
}

impl Render for Memory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("memory-panel")
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .p(px(SPACE_2))
                    .flex()
                    .gap(px(SPACE_1))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.query).accessibility_label("Search memory")),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| crate::ui::kit::ErrorMark::new("memory-error", error)),
                    )
                    .child(
                        Button::new("memory-add")
                            .ghost()
                            .label("Add note")
                            .accessibility_label("Add note")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.emit(OpenNote {
                                    note: None,
                                    user: view.user,
                                })
                            })),
                    ),
            )
            .child(
                div()
                    .id("memory-scroll")
                    .track_scroll(&self.scroll)
                    .child(self.rows(cx)),
            )
    }
}

pub(crate) struct NoteView {
    endpoint: Endpoint,
    note: Option<Note>,
    user: bool,
    editing: bool,
    promoting: bool,
    pending: bool,
    error: Option<String>,
    /// The action whose button the error's ⚠ follows.
    failed: Failed,
    message: Option<String>,
    title: Entity<InputState>,
    kind: Entity<InputState>,
    area: Entity<InputState>,
    body: Entity<TextareaState>,
    target: Entity<InputState>,
    scroll: ScrollHandle,
    pub focus: FocusHandle,
}
impl EventEmitter<Saved> for NoteView {}
impl EventEmitter<Closed> for NoteView {}

impl NoteView {
    pub(crate) fn new(
        endpoint: Endpoint,
        note: Option<Note>,
        user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx));
        let kind = cx.new(|cx| InputState::new(window, cx));
        let area = cx.new(|cx| InputState::new(window, cx));
        let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 16));
        let target = cx.new(|cx| InputState::new(window, cx).placeholder("Spec id or AGENTS.md"));
        let mut view = Self {
            endpoint,
            editing: note.is_none(),
            note,
            user,
            promoting: false,
            pending: false,
            error: None,
            failed: Failed::Save,
            message: None,
            title,
            kind,
            area,
            body,
            target,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        view.fill(window, cx);
        view
    }

    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.note.as_ref();
        for (input, value) in [
            (&self.title, note.map_or("", |note| note.title.as_str())),
            (
                &self.kind,
                note.map_or(if self.user { "preference" } else { "fact" }, |note| {
                    note.kind.as_str()
                }),
            ),
            (
                &self.area,
                note.map_or("general", |note| note.area.as_str()),
            ),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.body.update(cx, |input, cx| {
            input.set_value(note.map_or("", |note| note.body.as_str()), window, cx)
        });
    }

    fn submit(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        self.message = None;
        let promotion = matches!(change, Change::Promote { .. });
        self.failed = match change {
            Change::Promote { .. } => Failed::Promote,
            Change::Retire { .. } => Failed::Retire,
            _ => Failed::Save,
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let request = Write {
            request: format!(
                "user-{}-{}-{}",
                crate::workspace_report::now_ms(),
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ),
            change,
        };
        let endpoint = self.endpoint.clone();
        let response = crate::settings::background(move || {
            daemon::request_json::<Note>(
                &endpoint,
                "POST",
                "/api/memory",
                Some(serde_json::to_value(request).map_err(|e| e.to_string())?),
            )
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = response.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(note) => {
                            view.note = Some(note.clone());
                            view.editing = false;
                            view.promoting = false;
                            if promotion {
                                view.message = Some("Request workspace created".into());
                            }
                            cx.emit(Saved(note));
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

    fn save(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().to_string();
        let body = self.body.read(cx).value().to_string();
        let kind = self.kind.read(cx).value().to_string();
        let area = self.area.read(cx).value().to_string();
        if title.trim().is_empty() || title.chars().count() > 80 || body.len() > 2048 {
            self.error = Some("Use a title of 1–80 characters and a body up to 2 KB.".into());
            self.failed = Failed::Save;
            cx.notify();
            return;
        }
        let change = if let Some(note) = &self.note {
            Change::Edit {
                id: note.id.clone(),
                title: Some(title),
                body: Some(body),
                kind: Some(kind),
                area: Some(area),
                expected_updated: Some(note.updated),
            }
        } else {
            Change::Add {
                title,
                body,
                kind,
                area,
                user: self.user,
            }
        };
        self.submit(change, cx);
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(note) = &self.note else {
            return;
        };
        self.pending = true;
        let endpoint = self.endpoint.clone();
        let path = format!("/api/memory/{}", daemon::path_segment(&note.id));
        let response = crate::settings::background(move || {
            daemon::request_json::<Note>(&endpoint, "GET", &path, None)
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = response.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.pending = false;
                    match result {
                        Ok(note) => {
                            view.note = Some(note);
                            view.editing = false;
                            view.error = None;
                            view.fill(window, cx);
                        }
                        Err(error) => {
                            view.error = Some(error);
                            view.failed = Failed::Reload;
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl NoteView {
    pub(crate) fn focus_title(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.title.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn name(&self) -> String {
        self.note
            .as_ref()
            .map_or_else(|| "New note".into(), |note| note.title.clone())
    }

    pub(crate) fn actions(&self, cx: &mut Context<Self>) -> Div {
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(SPACE_1));
        if self.editing {
            header = header
                .child(
                    Button::new("memory-save")
                        .label("Save")
                        .disabled(self.pending)
                        .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                )
                .children(self.error_mark(Failed::Save))
                .child(
                    Button::new("memory-cancel")
                        .ghost()
                        .label("Cancel")
                        .disabled(self.pending)
                        .on_click(cx.listener(|view, _, _, cx| {
                            if view.note.is_none() {
                                cx.emit(Closed);
                            } else {
                                view.editing = false;
                            }
                            view.error = None;
                            cx.notify();
                        })),
                );
        } else if self
            .note
            .as_ref()
            .is_some_and(|note| note.status == "active")
        {
            header = header
                .child(
                    Button::new("memory-edit")
                        .ghost()
                        .label("Edit")
                        .disabled(self.pending)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.fill(window, cx);
                            view.editing = true;
                            view.promoting = false;
                            view.title.read(cx).focus_handle(cx).focus(window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("memory-retire")
                        .ghost()
                        .label("Retire")
                        .disabled(self.pending)
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Some(note) = &view.note {
                                view.submit(
                                    Change::Retire {
                                        id: note.id.clone(),
                                        expected_updated: Some(note.updated),
                                    },
                                    cx,
                                );
                            }
                        })),
                )
                .children(self.error_mark(Failed::Retire))
                .child(
                    Button::new("memory-promote")
                        .ghost()
                        .label("Promote")
                        .disabled(self.pending)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.promoting = !view.promoting;
                            view.target.read(cx).focus_handle(cx).focus(window, cx);
                            cx.notify();
                        })),
                );
        }
        if self.note.is_some() {
            header = header.child(
                Button::new("memory-reload")
                    .ghost()
                    .label("Reload")
                    .disabled(self.pending)
                    .on_click(cx.listener(|view, _, window, cx| view.reload(window, cx))),
            );
        }
        // An error whose button isn't showing follows the last action.
        let shown = match self.failed {
            Failed::Save => self.editing,
            Failed::Retire => {
                !self.editing
                    && self
                        .note
                        .as_ref()
                        .is_some_and(|note| note.status == "active")
            }
            Failed::Promote => self.promoting,
            Failed::Reload => true,
        };
        header.children(if shown && self.failed != Failed::Reload {
            None
        } else {
            self.error_mark(self.failed)
        })
    }

    /// The ⚠ for the note's error, when it belongs after `at`'s button.
    fn error_mark(&self, at: Failed) -> Option<crate::ui::kit::ErrorMark> {
        (self.failed == at)
            .then(|| self.error.clone())
            .flatten()
            .map(|error| crate::ui::kit::ErrorMark::new("memory-note-error", error))
    }
}

/// The note action whose button an error follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failed {
    Save,
    Retire,
    Promote,
    Reload,
}

impl Render for NoteView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .max_w(px(BODY_MAX_WIDTH));
        if self.editing {
            for (label, input) in [
                ("Title", &self.title),
                (
                    if self.user {
                        "Kind (preference or environment)"
                    } else {
                        "Kind (fact, decision or convention)"
                    },
                    &self.kind,
                ),
                ("Area", &self.area),
            ] {
                content = content
                    .child(div().text_size(px(SMALL_TEXT)).child(label))
                    .child(
                        Input::new(input)
                            .accessibility_label(label)
                            .disabled(self.pending),
                    );
            }
            content = content
                .child(div().text_size(px(SMALL_TEXT)).child("Body"))
                .child(
                    Textarea::new(&self.body)
                        .accessibility_label("Memory body")
                        .disabled(self.pending),
                );
        } else if let Some(note) = &self.note {
            content = content
                .child(
                    div()
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{} · {} · {} · {}",
                            note.kind, note.area, note.author, note.status
                        )),
                )
                .child(
                    gpui_kit::base::TextView::markdown("memory-body", note.body.clone())
                        .selectable(true),
                );
        }
        if self.promoting {
            content = content
                .child(
                    Input::new(&self.target)
                        .accessibility_label("Promotion target")
                        .disabled(self.pending),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_1))
                        .child(
                            Button::new("memory-create-request")
                                .label("Create request")
                                .disabled(self.pending)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    if let Some(note) = &view.note {
                                        view.submit(
                                            Change::Promote {
                                                id: note.id.clone(),
                                                to: view.target.read(cx).value().to_string(),
                                            },
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .children(self.error_mark(Failed::Promote)),
                );
        }
        content = content.children(self.message.as_ref().map(|message| {
            div()
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .child(message.clone())
        }));
        div()
            .id("memory-note-view")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .track_scroll(&self.scroll)
            .child(content)
    }
}

impl Project {
    pub(super) fn memory_panel(
        _endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Memory> {
        let memory = cx.new(|cx| Memory::new(window, cx));
        cx.observe(&memory, |_, _, cx| cx.notify()).detach();
        memory
    }
}
