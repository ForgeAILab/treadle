use super::*;
use gpui_cn::{Input, InputEvent, InputState, Popover, SelectEvent};
use gpui_kit::{
    AppContext as _, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Role, ScrollHandle,
    Subscription,
    base::{Align, Button},
};

pub(crate) fn scope_button(id: &'static str, label: &str, selected: bool, chevron: bool) -> Button {
    Button::new(id)
        .aria_selected(selected)
        .w_full()
        .h(px(SETTINGS_SCOPE_SEGMENT_HEIGHT))
        .p_0()
        .min_w_0()
        .rounded(px(SETTINGS_SCOPE_SEGMENT_RADIUS))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .focus_visible(|style| style.border_color(rgb(ACCENT)))
        .when(selected, |button| button.bg(rgb(SELECTED)))
        .when(!selected, |button| {
            button
                .hover(|style| style.bg(rgb(HOVER)))
                .active(|style| style.bg(rgb(HOVER)))
        })
        .child(scope_label(label.into(), chevron, selected).w_full())
}

pub(crate) struct ScopeState {
    entries: Vec<SelectItem<String>>,
    selected: Option<String>,
    open: bool,
    highlighted: usize,
    focus: FocusHandle,
    menu_focus: FocusHandle,
    search: Option<Entity<InputState>>,
    query: String,
    typeahead_at: std::time::Instant,
    scroll: ScrollHandle,
    _search_subscription: Option<Subscription>,
}

impl EventEmitter<SelectEvent<String>> for ScopeState {}

impl Focusable for ScopeState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ScopeState {
    pub(crate) fn new(
        entries: Vec<SelectItem<String>>,
        selected: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = (entries.len() > 5)
            .then(|| cx.new(|cx| InputState::new(window, cx).placeholder("Search projects…")));
        let subscription = search.as_ref().map(|input| {
            cx.subscribe(input, |view, input, event, cx| {
                let query = input.read(cx).value();
                if matches!(event, InputEvent::Change) && view.query != query.as_str() {
                    view.query = query.to_string();
                    view.highlighted = 0;
                    view.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
                    cx.notify();
                }
            })
        });
        Self {
            entries,
            selected: (!selected.is_empty()).then_some(selected),
            open: false,
            highlighted: 0,
            focus: cx.focus_handle(),
            menu_focus: cx.focus_handle(),
            search,
            query: String::new(),
            typeahead_at: std::time::Instant::now(),
            scroll: ScrollHandle::new(),
            _search_subscription: subscription,
        }
    }

    pub(crate) fn is_searchable(&self) -> bool {
        self.search.is_some()
    }

    pub(crate) fn with_focus(mut self, focus: FocusHandle) -> Self {
        self.focus = focus;
        self
    }

    #[cfg(test)]
    pub(crate) fn entries(&self) -> &[SelectItem<String>] {
        &self.entries
    }

    #[cfg(test)]
    pub(crate) fn selected_value(&self) -> Option<&String> {
        self.selected.as_ref()
    }

    pub(crate) fn set_selected(
        &mut self,
        values: impl IntoIterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        self.selected = values
            .into_iter()
            .find(|value| self.entries.iter().any(|item| item.value() == value));
        cx.emit(SelectEvent::Changed(
            self.selected.iter().cloned().collect(),
        ));
        cx.notify();
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.query.clear();
        if let Some(search) = &self.search {
            search.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.highlighted = self
            .entries
            .iter()
            .position(|item| Some(item.value()) == self.selected.as_ref())
            .unwrap_or(0);
        self.scroll.scroll_to_item(self.highlighted);
        cx.emit(SelectEvent::OpenChanged(true));
        cx.notify();
    }

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.focus.focus(window, cx);
        cx.emit(SelectEvent::OpenChanged(false));
        cx.notify();
    }

    fn visible(&self) -> Vec<&SelectItem<String>> {
        self.entries
            .iter()
            .filter(|item| !self.is_searchable() || matches(item.label(), &self.query))
            .collect()
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.visible().len();
        match event.keystroke.key.as_str() {
            "up" => self.highlighted = self.highlighted.saturating_sub(1),
            "down" => self.highlighted = (self.highlighted + 1).min(count.saturating_sub(1)),
            "home" if !self.is_searchable() => self.highlighted = 0,
            "end" if !self.is_searchable() => self.highlighted = count.saturating_sub(1),
            "tab" => {
                self.close(window, cx);
                return;
            }
            "enter" | "space" if event.keystroke.key == "enter" || !self.is_searchable() => {
                if let Some(value) = self
                    .visible()
                    .get(self.highlighted)
                    .map(|item| item.value().clone())
                {
                    self.close(window, cx);
                    self.set_selected([value], cx);
                }
            }
            _ if !self.is_searchable()
                && !event.keystroke.modifiers.platform
                && !event.keystroke.modifiers.control =>
            {
                let Some(key) = &event.keystroke.key_char else {
                    return;
                };
                if key.chars().any(char::is_control) {
                    return;
                }
                if self.typeahead_at.elapsed().as_millis() >= 800 {
                    self.query.clear();
                }
                self.typeahead_at = std::time::Instant::now();
                self.query.push_str(&key.to_lowercase());
                if !self
                    .entries
                    .iter()
                    .any(|item| item.label().to_lowercase().starts_with(&self.query))
                {
                    self.query = key.to_lowercase();
                }
                if let Some(index) = self
                    .entries
                    .iter()
                    .position(|item| item.label().to_lowercase().starts_with(&self.query))
                {
                    self.highlighted = index;
                }
            }
            _ => return,
        }
        self.scroll.scroll_to_item(self.highlighted);
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

#[derive(IntoElement)]
pub(crate) struct ScopePicker {
    state: Entity<ScopeState>,
    label: SharedString,
    selected: bool,
}

impl ScopePicker {
    pub(crate) fn new(state: &Entity<ScopeState>, label: &str, selected: bool) -> Self {
        Self {
            state: state.clone(),
            label: label.to_owned().into(),
            selected,
        }
    }
}

impl RenderOnce for ScopePicker {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state;
        let (open, focus, menu_focus) = {
            let view = state.read(cx);
            (
                view.open,
                view.focus.clone(),
                view.search
                    .as_ref()
                    .map_or_else(|| view.menu_focus.clone(), |input| input.focus_handle(cx)),
            )
        };
        let change = state.clone();
        let content = state.clone();
        let trigger_keys = state.clone();
        Popover::new("settings-project")
            .align(Align::Start)
            .open(open)
            .track_focus(&menu_focus)
            .w(px(MAX_WIDTH))
            .trigger(
                scope_button("settings-project-trigger", &self.label, self.selected, true)
                    .track_focus(&focus)
                    .accessibility_label("Settings project")
                    .role(Role::ComboBox)
                    .aria_expanded(open)
                    .on_key_down(move |event, window, cx| {
                        if matches!(
                            event.keystroke.key.as_str(),
                            "up" | "down" | "enter" | "space"
                        ) && !open
                        {
                            trigger_keys.update(cx, |view, cx| view.open(window, cx));
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }),
            )
            .on_open_change(move |open, window, cx| {
                change.update(cx, |view, cx| {
                    if !open {
                        view.close(window, cx);
                        return;
                    }
                    view.open(window, cx);
                });
            })
            .content(move |_, cx| {
                let view = content.read(cx);
                let keys = content.clone();
                let mut menu = div()
                    .id("settings-project-menu")
                    .track_focus(&view.menu_focus)
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .text_size(px(UI_TEXT))
                    .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                    .capture_key_down(move |event, window, cx| {
                        keys.update(cx, |view, cx| view.key(event, window, cx));
                    });
                if let Some(search) = &view.search {
                    menu = menu.child(
                        Input::new(search)
                            .accessibility_label("Search projects")
                            .prefix(Icon::from(assets::IconName::Search).size(px(ICON)))
                            .h(px(ROW))
                            .mb(px(SPACE_1)),
                    );
                }
                let mut rows = div()
                    .id("settings-project-options")
                    .role(Role::ListBox)
                    .aria_label("Open projects")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .track_scroll(&view.scroll);
                let items = view.visible();
                if items.is_empty() {
                    rows = rows.child(
                        div()
                            .py(px(SPACE_3))
                            .text_center()
                            .text_color(rgb(MUTED))
                            .child("No matches"),
                    );
                }
                for (index, item) in items.into_iter().enumerate() {
                    let choose = content.clone();
                    let hover = content.clone();
                    let value = item.value().clone();
                    rows = rows.child(
                        Button::new(SharedString::from(format!(
                            "settings-project-option-{value}"
                        )))
                        .w_full()
                        .h(px(ROW))
                        .px(px(SPACE_2))
                        .rounded(px(ROW_RADIUS))
                        .focusable(false)
                        .role(Role::ListBoxOption)
                        .accessibility_label(item.label().clone())
                        .justify_start()
                        .gap(px(SPACE_2))
                        .aria_selected(view.selected.as_ref() == Some(item.value()))
                        .when(index == view.highlighted, |row| row.bg(rgb(HOVER)))
                        .on_hover(move |hovered, _, cx| {
                            if *hovered {
                                hover.update(cx, |view, cx| {
                                    view.highlighted = index;
                                    cx.notify();
                                });
                            }
                        })
                        .child(
                            div().w(px(ICON)).flex_none().children(
                                (view.selected.as_ref() == Some(item.value()))
                                    .then(|| Icon::from(assets::IconName::Check).size(px(ICON))),
                            ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(item.label().clone()),
                        )
                        .on_click(move |_, window, cx| {
                            choose.update(cx, |view, cx| {
                                view.close(window, cx);
                                view.set_selected([value.clone()], cx);
                            });
                        }),
                    );
                }
                menu.child(rows)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Render, TestAppContext};

    struct Host(Entity<ScopeState>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            ScopePicker::new(&self.0, "project-1", true)
        }
    }

    #[gpui_kit::test]
    fn searchable_scope_picker_confirms_the_filtered_endpoint(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let state = cx.new(|cx| {
                ScopeState::new(
                    (1..=6)
                        .map(|index| {
                            SelectItem::new(
                                format!("http://127.0.0.1:{}", 50000 + index),
                                format!("project-{index}"),
                            )
                        })
                        .collect(),
                    "http://127.0.0.1:50001".into(),
                    window,
                    cx,
                )
            });
            state.read(cx).focus_handle(cx).focus(window, cx);
            Host(state)
        });
        cx.simulate_keystrokes(window.into(), "down");
        cx.simulate_input(window.into(), "project-6");
        cx.run_until_parked();
        window
            .update(cx, |host, _, cx| {
                let state = host.0.read(cx);
                assert!(state.open);
                assert_eq!(state.query, "project-6");
                assert_eq!(state.visible().len(), 1);
                assert_eq!(state.visible()[0].label().as_ref(), "project-6");
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        window
            .update(cx, |host, window, cx| {
                let state = host.0.read(cx);
                assert_eq!(state.selected_value().unwrap(), "http://127.0.0.1:50006");
                assert!(!state.open);
                assert!(state.focus.is_focused(window));
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn scope_picker_pointer_selection_closes_the_menu(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let (host, cx) = cx.add_window_view(|window, cx| {
            let state = cx.new(|cx| {
                ScopeState::new(
                    vec![
                        SelectItem::new("alpha".into(), "Alpha"),
                        SelectItem::new("beta".into(), "Beta"),
                    ],
                    "alpha".into(),
                    window,
                    cx,
                )
            });
            state.read(cx).focus_handle(cx).focus(window, cx);
            Host(state)
        });
        cx.simulate_keystrokes("enter");
        let point = cx.update(|window, cx| {
            assert!(host.read(cx).0.read(cx).open);
            gpui_kit::base::test_support::find(window, &[], &"settings-project-option-beta".into())
                .expect("Beta option is visible")
                .bounds()
                .center()
        });
        cx.simulate_click(point, Default::default());
        cx.update(|_, cx| {
            let state = host.read(cx).0.read(cx);
            assert_eq!(state.selected_value().unwrap(), "beta");
            assert!(!state.open);
        });
    }

    #[gpui_kit::test]
    fn scope_picker_typeahead_and_escape_preserve_selection(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let state = cx.new(|cx| {
                ScopeState::new(
                    vec![
                        SelectItem::new("alpha".into(), "Alpha"),
                        SelectItem::new("beta".into(), "Beta"),
                    ],
                    "alpha".into(),
                    window,
                    cx,
                )
            });
            state.read(cx).focus_handle(cx).focus(window, cx);
            Host(state)
        });
        cx.simulate_keystrokes(window.into(), "enter b space");
        window
            .update(cx, |host, _, cx| {
                assert_eq!(host.0.read(cx).selected_value().unwrap(), "beta")
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "space up escape");
        window
            .update(cx, |host, window, cx| {
                let state = host.0.read(cx);
                assert!(!state.open);
                assert_eq!(state.selected_value().unwrap(), "beta");
                assert!(state.focus.is_focused(window));
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "down tab");
        window
            .update(cx, |host, _, cx| assert!(!host.0.read(cx).open))
            .unwrap();
    }
}
