//! Shared compact pickers. GPUI owns focus, popup placement and list navigation.

use crate::theme::*;
use gpui_cn::{
    ActiveTheme as _, Icon, Select as NativeSelect, SelectEntry, SelectItem, SelectState,
};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Task, Window, assets,
    base::{Disableable as _, TestSupportExt as _},
    div,
    prelude::FluentBuilder as _,
    px, rgb,
};

pub const MIN_WIDTH: f32 = 120.;
pub const MAX_WIDTH: f32 = 280.;

fn select_trigger_style() -> gpui_kit::StyleRefinement {
    gpui_kit::StyleRefinement::default()
        .w_full()
        .h(px(ROW - 2.))
        .min_h_0()
        .border_0()
        .rounded(px(ROW_RADIUS - 1.))
        .bg(gpui_kit::transparent_black())
}

mod scope;
pub(crate) use scope::{ScopePicker, ScopeState, scope_button};

pub(crate) fn scope_label(label: SharedString, chevron: bool, selected: bool) -> gpui_kit::Div {
    div()
        .h_full()
        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
        .text_size(px(UI_TEXT))
        .font_weight(gpui_kit::FontWeight::NORMAL)
        .text_color(rgb(if selected { TEXT } else { MUTED }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(SPACE_1))
        .child(
            div()
                .id(SharedString::from(format!("settings-scope-label-{label}")))
                .role(gpui_kit::Role::Label)
                .aria_label(label.clone())
                .h(px(SETTINGS_ROW_LINE_HEIGHT))
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(label),
        )
        .when(chevron, |group| {
            group.child(
                Icon::from(assets::IconName::ChevronDown)
                    .size(px(ICON))
                    .flex_none(),
            )
        })
}

struct Typeahead {
    owner: gpui_kit::EntityId,
    query: String,
    at: std::time::Instant,
}
impl gpui_kit::Global for Typeahead {}

pub fn matches(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .all(|part| {
            label.split(|c: char| !c.is_alphanumeric()).any(|word| {
                word.starts_with(part) || {
                    let mut chars = word.chars();
                    part.chars().all(|c| chars.by_ref().any(|other| other == c))
                }
            })
        })
}

fn filtered(
    entries: &[SelectEntry<String>],
    query: &str,
    free_text: bool,
) -> Vec<SelectEntry<String>> {
    let mut rows = Vec::new();
    let mut group = None;
    for entry in entries {
        match entry {
            SelectEntry::Label(label) => group = Some(label.clone()),
            SelectEntry::Item(item) if matches(item.label(), query) => {
                if let Some(label) = group.take() {
                    rows.push(SelectEntry::label(label));
                }
                rows.push(entry.clone());
            }
            _ => {}
        }
    }
    let value = query.trim();
    if free_text
        && !value.is_empty()
        && !entries
            .iter()
            .filter_map(SelectEntry::item)
            .any(|i| i.value() == value)
    {
        rows.push(SelectItem::new(value.to_owned(), format!("Use \"{value}\"")).into());
    }
    rows
}

pub struct Combobox;

impl Combobox {
    pub fn state(
        entries: impl IntoIterator<Item = impl Into<SelectEntry<String>>>,
        selected: String,
        placeholder: &'static str,
        free_text: bool,
        window: &mut Window,
        cx: &mut Context<SelectState<String>>,
    ) -> SelectState<String> {
        let mut entries: Vec<_> = entries.into_iter().map(Into::into).collect();
        if free_text
            && !selected.is_empty()
            && !entries
                .iter()
                .filter_map(SelectEntry::item)
                .any(|i| *i.value() == selected)
        {
            entries.push(SelectItem::new(selected.clone(), selected.clone()).into());
        }
        SelectState::new(entries.clone(), cx)
            .with_selected([selected])
            .with_row_height(px(31.))
            .with_search_handler(
                placeholder,
                move |query, _| {
                    let query = if placeholder.starts_with("Search models") {
                        query
                            .chars()
                            .filter(|c| !c.is_whitespace() && !c.is_control())
                            .collect::<String>()
                    } else {
                        query.to_string()
                    };
                    Task::ready(filtered(&entries, &query, free_text))
                },
                window,
                cx,
            )
    }
}

#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    state: Entity<SelectState<String>>,
    placeholder: SharedString,
    label: SharedString,
    disabled: bool,
}

impl Select {
    pub fn new(
        id: impl Into<SharedString>,
        state: &Entity<SelectState<String>>,
        placeholder: &str,
        label: impl Into<SharedString>,
        disabled: bool,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            placeholder: placeholder.to_owned().into(),
            label: label.into(),
            disabled,
        }
    }
}

impl RenderOnce for Select {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            state,
            placeholder,
            label,
            disabled,
        } = self;
        let model_field = id.as_ref() == "profile-model";
        let review_field = id.as_ref() == "review-profile";
        let item_id = id.clone();
        let hovered_fill = cx.theme().secondary();
        let open_fill = cx.theme().selected;
        let open = state.read(cx).is_open();
        let typeahead = state.clone();
        div()
            .id(SharedString::from(format!("picker-{id}")))
            .test_support()
            .min_w(px(MIN_WIDTH))
            .max_w(px(MAX_WIDTH))
            .h(px(ROW))
            .flex_none()
            .rounded(px(ROW_RADIUS))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(BACKGROUND))
            .when(!disabled && !open, |trigger| {
                trigger.hover(move |style| style.bg(hovered_fill))
            })
            .when(open, |trigger| trigger.bg(open_fill))
            .capture_key_down(move |event, window, cx| {
                if model_field && event.keystroke.key == "space" {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .on_key_down(move |event, window, cx| {
                if model_field && event.keystroke.key == "space" {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if !typeahead.read(cx).is_searchable()
                    && !disabled
                    && let Some(key) = event.keystroke.key_char.as_deref()
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.control
                {
                    let owner = typeahead.entity_id();
                    let key = key.to_lowercase();
                    let now = std::time::Instant::now();
                    let previous = cx
                        .try_global::<Typeahead>()
                        .filter(|tracker| {
                            tracker.owner == owner
                                && now.duration_since(tracker.at).as_millis() < 800
                        })
                        .map(|tracker| tracker.query.clone())
                        .unwrap_or_default();
                    let mut query = format!("{previous}{key}");
                    if !typeahead
                        .read(cx)
                        .entries()
                        .iter()
                        .filter_map(SelectEntry::item)
                        .any(|item| {
                            !item.is_disabled() && item.label().to_lowercase().starts_with(&query)
                        })
                    {
                        query = key;
                    }
                    cx.set_global(Typeahead {
                        owner,
                        query: query.clone(),
                        at: now,
                    });
                    typeahead.update(cx, |state, cx| {
                        state.open(window, cx);
                        state.highlight_first(cx);
                        let count = state.entries().len();
                        for _ in 0..count {
                            if state
                                .highlighted()
                                .is_some_and(|item| item.label().to_lowercase().starts_with(&query))
                            {
                                break;
                            }
                            state.move_highlight(1, cx);
                        }
                    });
                }
            })
            .child(
                NativeSelect::new(id.clone(), &state)
                    .ghost()
                    .size(gpui_cn::ButtonSize::Default)
                    .w_full()
                    .h_full()
                    .trigger_style(select_trigger_style())
                    .accessibility_label(label)
                    .placeholder(placeholder.clone())
                    .disabled(disabled)
                    .chevron(false)
                    .align(gpui_kit::base::Align::End)
                    .when(review_field, |picker| picker.menu_width(px(280.)))
                    .empty_text("No matches")
                    .render_value(move |items, _, _| {
                        div()
                            .id(SharedString::from(format!("picker-value-{id}")))
                            .test_support()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .text_size(px(UI_TEXT))
                            .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                            .text_color(rgb(TEXT))
                            .child(
                                div()
                                    .id(SharedString::from(format!("picker-label-{id}")))
                                    .test_support()
                                    .h(px(SETTINGS_ROW_LINE_HEIGHT))
                                    .min_w(px(
                                        if items
                                            .first()
                                            .and_then(|item| item.description_text())
                                            .is_some_and(|text| !text.is_empty())
                                        {
                                            0.
                                        } else {
                                            78.
                                        },
                                    ))
                                    .max_w(px(
                                        if items
                                            .first()
                                            .and_then(|item| item.description_text())
                                            .is_some_and(|text| !text.is_empty())
                                        {
                                            168.
                                        } else {
                                            236.
                                        },
                                    ))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(
                                        items
                                            .first()
                                            .map(|item| {
                                                if item.label().starts_with("Use \"") {
                                                    item.value().clone().into()
                                                } else {
                                                    item.label().clone()
                                                }
                                            })
                                            .unwrap_or_else(|| placeholder.clone()),
                                    ),
                            )
                            .when_some(
                                items
                                    .first()
                                    .and_then(|item| item.description_text())
                                    .filter(|text| !text.is_empty())
                                    .cloned(),
                                |trigger, tag| {
                                    trigger.child(
                                        div()
                                            .text_color(rgb(MUTED))
                                            .text_size(px(SMALL_TEXT))
                                            .child(format!("· {tag}")),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("picker-chevron-{id}")))
                                    .test_support()
                                    .size(px(ICON))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::from(assets::IconName::ChevronsUpDown)
                                            .size(px(ICON))
                                            .text_color(rgb(MUTED)),
                                    ),
                            )
                            .into_any_element()
                    })
                    .render_label(|label, _, _| {
                        div()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .px(px(SPACE_3))
                            .text_size(px(SMALL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(label.clone())
                    })
                    .render_item(move |item, row, _, _| {
                        let id: &str = item_id.as_ref();
                        div()
                            .id(SharedString::from(format!(
                                "picker-item-{id}-{}",
                                item.value()
                            )))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .px(px(SPACE_1))
                            .h(px(28.))
                            .w_full()
                            .text_size(px(UI_TEXT))
                            .text_color(rgb(if row.is_disabled() { MUTED } else { TEXT }))
                            .when(!review_field, |content| {
                                content.child(div().w(px(ICON)).flex_none().children(
                                    row.is_selected().then(|| {
                                        Icon::from(assets::IconName::Check).size(px(ICON))
                                    }),
                                ))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .when(
                                        id == "terminal-font_family"
                                            && item.value() != "__all_fonts",
                                        |label| label.font_family(item.value().clone()),
                                    )
                                    .child(item.label().clone()),
                            )
                            .when_some(
                                item.description_text()
                                    .filter(|text| !text.is_empty())
                                    .cloned(),
                                |row, description| {
                                    row.child(
                                        div()
                                            .when(id == "review-profile", |tag| {
                                                tag.w(px(96.))
                                                    .flex_none()
                                                    .text_right()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                            })
                                            .text_size(px(SMALL_TEXT))
                                            .text_color(rgb(MUTED))
                                            .child(description),
                                    )
                                },
                            )
                            .when(id == "review-profile", |content| {
                                content.child(div().w(px(ICON)).flex_none().children(
                                    row.is_selected().then(|| {
                                        Icon::from(assets::IconName::Check).size(px(ICON))
                                    }),
                                ))
                            })
                            .when(row.is_disabled(), |row| {
                                let reason = item
                                    .description_text()
                                    .cloned()
                                    .unwrap_or_else(|| "Unavailable".into());
                                let reason = crate::short_text::clip(
                                    &reason,
                                    crate::short_text::Limit::Tooltip,
                                );
                                row.tooltip(move |_, cx| {
                                    gpui_cn::Tooltip::build(reason.clone(), cx)
                                })
                            })
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Focusable as _, IntoElement, Render};

    #[core::prelude::v1::test]
    fn outlined_picker_inner_trigger_has_no_fill_or_border() {
        let style = select_trigger_style();
        assert_eq!(style.size.width, Some(gpui_kit::relative(1.).into()));
        assert_eq!(style.size.height, Some(px(ROW - 2.).into()));
        assert_eq!(style.border_widths.top, Some(px(0.).into()));
        assert_eq!(style.border_widths.bottom, Some(px(0.).into()));
        assert_eq!(style.background, Some(gpui_kit::transparent_black().into()));
    }

    #[gpui_kit::test]
    fn outlined_picker_trigger_fills_its_box_and_centres_the_value(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut picker = None;
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|cx| {
                SelectState::new(
                    [
                        SelectItem::new("pause".into(), "Pause"),
                        SelectItem::new("close".into(), "Close"),
                        SelectItem::new("off".into(), "Off"),
                    ],
                    cx,
                )
                .with_selected(["pause".into()])
            });
            cx.observe(&state, |_, _, cx| cx.notify()).detach();
            picker = Some(state.clone());
            Host(state)
        });
        let picker = picker.unwrap();
        for open in [false, true] {
            cx.update_window(window.into(), |_, window, cx| {
                if open {
                    picker.update(cx, |state, cx| state.open(window, cx));
                }
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.hover("picker-test-picker", cx);
                window.render_frame(cx);
                let outer = window.find("picker-test-picker").bounds();
                let inner = window
                    .find(gpui_kit::ElementId::NamedChild(
                        gpui_kit::ElementId::from("test-picker").into(),
                        "trigger".into(),
                    ))
                    .bounds();
                assert_eq!(outer.size.height, px(ROW));
                assert_eq!(inner.left(), outer.left() + px(1.));
                assert_eq!(inner.top(), outer.top() + px(1.));
                assert_eq!(inner.size.width, outer.size.width - px(2.));
                assert_eq!(inner.size.height, outer.size.height - px(2.));
                for id in ["picker-label-test-picker", "picker-chevron-test-picker"] {
                    assert_eq!(
                        window.find(id).bounds().center().y,
                        outer.center().y,
                        "{id}, open: {open}"
                    );
                }
                let expected = if open {
                    cx.theme().selected
                } else {
                    cx.theme().secondary()
                };
                let scale = window.scale_factor();
                let fills: Vec<_> = window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| {
                        quad.background.as_solid().is_some_and(|fill| fill.a > 0.)
                            && quad.bounds.left().0 >= f32::from(outer.left()) * scale
                            && quad.bounds.top().0 >= f32::from(outer.top()) * scale
                            && quad.bounds.right().0 <= f32::from(outer.right()) * scale
                            && quad.bounds.bottom().0 <= f32::from(outer.bottom()) * scale
                    })
                    .collect();
                assert_eq!(fills.len(), 1, "one outer fill, open: {open}");
                assert_eq!(fills[0].background.as_solid(), Some(expected));
                assert_eq!(
                    fills[0].bounds.size.width.0,
                    f32::from(outer.size.width) * scale
                );
                assert_eq!(
                    fills[0].bounds.size.height.0,
                    f32::from(outer.size.height) * scale
                );
            })
            .unwrap();
        }
    }

    #[core::prelude::v1::test]
    fn search_matches_each_word_prefix_or_fuzzy_word() {
        assert!(matches("JetBrains Mono", "jet mo"));
        assert!(matches("JetBrains Mono", "jbr mono"));
        assert!(!matches("JetBrains Mono", "jet sans"));
        assert!(matches("Claude review", "REV"));
    }

    #[core::prelude::v1::test]
    fn project_search_accepts_the_projects_exact_punctuated_name() {
        assert!(matches("project-6", "project-6"));
        assert!(matches("project-6", "project 6"));
        assert!(matches("sample_app", "sample_app"));
        assert!(!matches("project-5", "project-6"));
    }

    #[core::prelude::v1::test]
    fn custom_values_and_groups_survive_filtering() {
        let entries = vec![
            SelectEntry::label("Global"),
            SelectItem::new("claude".into(), "Claude review").into(),
            SelectEntry::label("Project"),
            SelectItem::new("codex".into(), "Codex").into(),
        ];
        let rows = filtered(&entries, "review", false);
        assert_eq!(rows.len(), 2);
        assert!(matches!(&rows[0], SelectEntry::Label(label) if label == "Global"));
        let rows = filtered(&entries, "future-model", true);
        assert_eq!(
            rows.last().unwrap().item().unwrap().label(),
            "Use \"future-model\""
        );
        assert_eq!(filtered(&entries, "codex", true).len(), 2);
        assert!(filtered(&entries, "missing", false).is_empty());
    }

    #[gpui_kit::test]
    fn combobox_search_focus_and_free_text_confirmation(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let state = cx.new(|cx| {
                Combobox::state(
                    [SelectItem::new("known".into(), "Known")],
                    String::new(),
                    "Search models…",
                    true,
                    window,
                    cx,
                )
            });
            state.read(cx).focus_handle(cx).focus(window, cx);
            Host(state)
        });
        cx.simulate_keystrokes(window.into(), "down");
        cx.simulate_input(window.into(), "future-model");
        cx.run_until_parked();
        window
            .update(cx, |host, _, cx| {
                assert_eq!(host.0.read(cx).query(cx).as_str(), "future-model");
                assert_eq!(
                    host.0.read(cx).highlighted().unwrap().label().as_ref(),
                    "Use \"future-model\""
                );
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        window
            .update(cx, |host, _, cx| {
                assert_eq!(host.0.read(cx).selected_value().unwrap(), "future-model");
                assert!(!host.0.read(cx).is_open());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn project_combobox_confirms_the_filtered_endpoint(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let state = cx.new(|cx| {
                Combobox::state(
                    (1..=6).map(|index| {
                        SelectItem::new(
                            format!("http://127.0.0.1:{}", 50000 + index),
                            format!("project-{index}"),
                        )
                    }),
                    "http://127.0.0.1:50001".into(),
                    "Search projects…",
                    false,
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
                assert_eq!(host.0.read(cx).query(cx).as_str(), "project-6");
                assert_eq!(host.0.read(cx).entries().len(), 1);
                assert_eq!(
                    host.0.read(cx).highlighted().unwrap().label().as_ref(),
                    "project-6"
                );
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        window
            .update(cx, |host, _, cx| {
                assert_eq!(
                    host.0.read(cx).selected_value().unwrap(),
                    "http://127.0.0.1:50006"
                );
                assert!(!host.0.read(cx).is_open());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn arrow_enter_escape_and_typeahead_work_through_keyboard_events(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let state = cx.new(|cx| {
                SelectState::new(
                    [
                        SelectItem::new("first".into(), "First"),
                        SelectItem::new("disabled".into(), "Disabled").disabled(true),
                        SelectItem::new("last".into(), "Last"),
                    ],
                    cx,
                )
                .with_selected(["first".into()])
            });
            state.read(cx).focus_handle(cx).focus(window, cx);
            Host(state)
        });
        cx.simulate_keystrokes(window.into(), "down down enter");
        window
            .update(cx, |host, _, cx| {
                assert_eq!(host.0.read(cx).selected_value().unwrap(), "last");
                assert!(!host.0.read(cx).is_open());
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "f escape");
        window
            .update(cx, |host, _, cx| {
                assert!(!host.0.read(cx).is_open());
                assert_eq!(host.0.read(cx).selected_value().unwrap(), "last");
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn keyboard_walk_skips_disabled_and_confirm_returns_focus(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
        });
        let window = cx.add_window(|window, cx| {
            let state = cx.new(|cx| {
                SelectState::new(
                    [
                        SelectItem::new("first".into(), "First"),
                        SelectItem::new("disabled".into(), "Disabled").disabled(true),
                        SelectItem::new("last".into(), "Last"),
                    ],
                    cx,
                )
                .with_selected(["first".into()])
            });
            let _ = window;
            Host(state)
        });
        window
            .update(cx, |host, window, cx| {
                host.0.update(cx, |state, cx| {
                    state.open(window, cx);
                    state.move_highlight(1, cx);
                    assert_eq!(state.highlighted().unwrap().value(), "last");
                    state.choose_highlighted(window, cx);
                    assert_eq!(state.selected_value().unwrap(), "last");
                    assert!(!state.is_open());
                    assert!(state.focus_handle(cx).is_focused(window));
                    state.open(window, cx);
                    state.close(window, cx);
                    assert_eq!(state.selected_value().unwrap(), "last");
                })
            })
            .unwrap();
    }

    struct Host(Entity<SelectState<String>>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Select::new("test-picker", &self.0, "Choose", "Test picker", false)
        }
    }
}
