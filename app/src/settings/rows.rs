use super::*;
use gpui_cn::Icon;
use gpui_kit::assets::IconName;

pub(super) fn source_tag(source: &str, read_only: bool) -> Stateful<Div> {
    let source = match source {
        "global" => "Global",
        "project" | "treadle" => "Project",
        "override" => "Overridden here",
        "native" => "Native",
        source => source,
    };
    div()
        .id("profile-source")
        .role(AccessibleRole::Label)
        .aria_label(format!(
            "{source} profile{}",
            if read_only { ", read only" } else { "" }
        ))
        .flex_none()
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(px(SPACE_1))
        .px(px(SPACE_1))
        .rounded(px(ROW_RADIUS))
        .bg(rgb(TAB_BAR))
        .text_color(rgb(MUTED))
        .text_size(px(DETAIL_TEXT))
        .when(read_only, |tag| {
            tag.child(gpui_cn::Icon::from(gpui_kit::assets::IconName::Lock).size(px(ICON)))
        })
        .child(source.to_owned())
}

pub(super) fn profile_icon_button(
    id: String,
    icon: IconName,
    label: String,
    tooltip: &str,
) -> Button {
    profile_action_button(id, label, tooltip).icon(Icon::from(icon).size(px(16.)))
}

pub(super) fn profile_action_button(id: String, label: String, tooltip: &str) -> Button {
    Button::new(SharedString::from(id))
        .ghost()
        .accessibility_label(label)
        .tooltip(tooltip.to_owned())
        .w(px(ROW))
        .h(px(ROW))
        .min_h(px(ROW))
        .max_h(px(ROW))
        .p_0()
        .flex_none()
}

pub(super) fn profile_action_slot() -> Div {
    div().w(px(ROW)).h(px(ROW)).flex_none().relative()
}

pub(super) fn section_label(title: &str) -> String {
    if title == "PAIR IPHONE" {
        return "Pair iPhone".into();
    }
    if title == "WHEN TREADLE QUITS" {
        return "When Treadle quits".into();
    }
    let mut label = title.to_ascii_lowercase();
    if let Some(first) = label.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    label
}

pub(super) fn section(title: &'static str) -> Stateful<Div> {
    let label = section_label(title);
    section_heading(label.clone())
        .id(SharedString::from(format!("section-{title}")))
        .role(AccessibleRole::Heading)
        .aria_level(2)
        .aria_label(label)
        .line_height(px(SMALL_TEXT))
        .pb(px(SETTINGS_SECTION_RULE_GAP))
        .h_auto()
        .mt(px(SETTINGS_SECTION_SPACE))
        .mb(px(SETTINGS_SECTION_BODY_GAP))
        .font_family("JetBrains Mono")
        .font_weight(FontWeight::NORMAL)
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .border_b_1()
        .border_color(rgb(GUIDE))
        .flex()
        .items_center()
}
pub(super) fn row_text() -> Div {
    div()
        .min_w_0()
        .max_w(px(BODY_MAX_WIDTH))
        .text_size(px(UI_TEXT))
        .text_color(rgb(TEXT))
        .line_height(px(BODY_LINE_HEIGHT))
}
pub(super) fn metadata(text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    row_text()
        .id("metadata")
        .when(!text.is_empty(), |label| {
            label.role(AccessibleRole::Label).aria_label(text.clone())
        })
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(text)
}
/// A Settings error's ⚠, for after the label, heading or button of what
/// failed.
pub(super) fn error_mark(
    id: impl Into<SharedString>,
    error: impl Into<SharedString>,
) -> crate::ui::kit::ErrorMark {
    crate::ui::kit::ErrorMark::new(id.into(), error)
}

pub(super) fn error_frame(input: impl IntoElement, invalid: bool) -> Div {
    // The library's focused state overrides a plain border refinement. Paint
    // validation last so focus cannot turn an invalid field blue.
    div()
        .w_full()
        .min_w_0()
        .relative()
        .child(input)
        .when(invalid, |frame| {
            frame.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(ROW_RADIUS))
                    .border_2()
                    .border_color(rgb(RED)),
            )
        })
}

pub(super) fn validated_input(
    state: &Entity<InputState>,
    label: &str,
    error: Option<&str>,
    disabled: bool,
) -> Div {
    error_frame(
        Input::new(state)
            .text_size(px(UI_TEXT))
            .h(px(ROW))
            .disabled(disabled)
            .rounded(px(ROW_RADIUS))
            .accessibility_label(match error {
                Some(error) => format!("{label}: {error}"),
                None => label.into(),
            }),
        error.is_some(),
    )
}

pub(super) fn settings_select(
    id: &'static str,
    state: &Entity<SelectState<String>>,
    placeholder: &str,
    label: impl Into<SharedString>,
    disabled: bool,
) -> crate::picker::Select {
    crate::picker::Select::new(id, state, placeholder, label, disabled)
}

impl Settings {
    pub(super) fn setting_row(
        &self,
        id: &str,
        label: &str,
        about: &str,
        control: impl IntoElement,
    ) -> Stateful<Div> {
        self.setting_row_labelled(id, label, about, control, None)
    }

    pub(super) fn setting_row_labelled(
        &self,
        id: &str,
        label: &str,
        about: &str,
        control: impl IntoElement,
        field: Option<&Entity<InputState>>,
    ) -> Stateful<Div> {
        self.setting_row_failing(id, label, about, control, field, None)
    }

    /// A setting row whose ⚠ shows `error`, or else the row's write error.
    pub(super) fn setting_row_failing(
        &self,
        id: &str,
        label: &str,
        about: &str,
        control: impl IntoElement,
        field: Option<&Entity<InputState>>,
        error: Option<&str>,
    ) -> Stateful<Div> {
        let error = error.map(str::to_owned).or_else(|| self.row_error(id));
        div()
            .id(SharedString::from(format!("setting-row-{id}")))
            .w_full()
            .min_w_0()
            .child(
                setting_row_labelled(
                    id,
                    label,
                    about,
                    control,
                    field,
                    self.label_extra(id, label, error),
                )
                .when(self.last_row(id), |row| row.border_b_0()),
            )
            .when_some(self.row_notes.get(id), |row, note| {
                row.child(metadata(note.clone()).py(px(SPACE_1)))
            })
            .anchor_scroll(
                self.row_anchors
                    .get(&format!("{:?}/{id}", self.page))
                    .cloned(),
            )
            .when(!self.row_matches(id), |row| row.hidden())
    }

    /// What follows a row's label: its error's ⚠, then `title_extra`.
    pub(super) fn label_extra(
        &self,
        id: &str,
        label: &str,
        error: Option<String>,
    ) -> Option<AnyElement> {
        let extra = self.title_extra(id, label);
        if error.is_none() {
            return extra;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .children(error.map(|error| error_mark(format!("write-error-{id}"), error)))
                .children(extra)
                .into_any_element(),
        )
    }

    pub(super) fn title_extra(&self, id: &str, label: &str) -> Option<AnyElement> {
        let modified = self.draft.modified(id);
        let owner = self.owner.clone();
        let key = id.to_owned();
        modified.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .when(
                    !self.draft.global && self.draft.row_overridden(id),
                    |title| {
                        title.child(
                            source_tag("● Overridden here", false)
                                .id("setting-source")
                                .aria_label("Overridden here")
                                .test_support(),
                        )
                    },
                )
                .child(
                    Button::new(SharedString::from(format!("reset-{id}")))
                        .ghost()
                        .icon(Icon::from(IconName::Undo).size(px(ICON)))
                        .accessibility_label(format!(
                            "Reset {label} to {}",
                            if self.draft.global {
                                "default"
                            } else {
                                "All projects"
                            }
                        ))
                        .h(px(SETTINGS_RESET_SIZE))
                        .w(px(SETTINGS_RESET_SIZE))
                        .disabled(self.busy())
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                if view.draft.layers.is_some()
                                    && let Some(path) = Config::row_path(&key)
                                {
                                    view.row_errors.remove(&key);
                                    view.row_notes.remove(&key);
                                    view.writer.operation(
                                        &view.endpoint,
                                        view.draft.global,
                                        &key,
                                        Some(path),
                                        None,
                                        None,
                                    );
                                    cx.notify();
                                    return;
                                }
                                let mut config = view.draft.clone();
                                if config.reset(&key) {
                                    let presented = view.presented.clone();
                                    view.install(config, window, cx);
                                    view.presented = presented;
                                    view.commit(&key, cx);
                                }
                                cx.notify();
                            });
                        }),
                )
                .into_any_element()
        })
    }

    pub(super) fn last_row(&self, id: &str) -> bool {
        let rows = self.search_entries();
        let Some(current) = rows.iter().find(|row| row.id == id) else {
            return false;
        };
        rows.iter()
            .filter(|row| {
                row.page == current.page
                    && row.section == current.section
                    && row.score(&self.query).is_some()
            })
            .last()
            .is_some_and(|row| row.id == id)
    }

    /// A section heading with an error's ⚠ after its title.
    pub(super) fn section_with_error(
        &self,
        title: &'static str,
        error: Option<crate::ui::kit::ErrorMark>,
    ) -> Stateful<Div> {
        self.section(title)
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .children(error)
    }

    pub(super) fn section(&self, title: &'static str) -> Stateful<Div> {
        section(title)
            .anchor_scroll(self.anchors.get(&(self.page, title)).cloned())
            .when(
                self.page
                    .sections()
                    .iter()
                    .find(|section| self.section_matches(section))
                    .is_some_and(|section| *section == title),
                |section| section.mt_0(),
            )
            .when(!self.section_matches(title), |section| section.hidden())
    }

    pub(super) fn toggle_row(
        &self,
        key: &'static str,
        label: &'static str,
        about: &'static str,
        checked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.setting_row(
            key,
            label,
            about,
            Switch::new(key)
                .checked(checked)
                .disabled(self.busy())
                .accessibility_label(label)
                .on_change(cx.listener(move |view, checked, _, cx| {
                    match key {
                        "memory-track" => view.draft.memory.track_in_git = *checked,
                        "requests-approve-plan" => view.draft.requests.approve_plan = *checked,
                        "allow-yolo" => {
                            view.draft.allow_yolo = *checked;
                            if let Some(editor) = &view.editor {
                                editor.update(cx, |editor, cx| {
                                    editor.allow_yolo = *checked;
                                    cx.notify();
                                });
                            }
                        }
                        "review-enabled" => view.draft.review.enabled = *checked,
                        "review-auto-fix" => view.draft.review.auto_fix = *checked,
                        "review-close-after-verdict" => {
                            view.draft.review.close_after_verdict = *checked
                        }
                        "review-hibernate-on-pass" => {
                            view.draft.review.hibernate_on_pass = *checked
                        }
                        "notify-waiting" => view.draft.notify.waiting = *checked,
                        "notify-stuck" => view.draft.notify.stuck = *checked,
                        "notify-done" => view.draft.notify.done = *checked,
                        "notify-hold" => view.draft.notify.hold = *checked,
                        _ => return,
                    }
                    view.commit(key, cx);
                })),
        )
    }
}

pub(crate) fn setting_row_labelled(
    id: &str,
    label: &str,
    about: &str,
    control: impl IntoElement,
    field: Option<&Entity<InputState>>,
    title_extra: Option<AnyElement>,
) -> Stateful<Div> {
    let visible_label = match field {
        Some(field) => gpui_cn::Label::new(
            if matches!(label, "Name" | "Model" | "Extra arguments (JSON)") {
                "field-label-focus"
            } else {
                "label-focus"
            },
            label.to_owned(),
        )
        .for_field(field)
        .text_size(px(UI_TEXT))
        .text_color(rgb(TEXT))
        .into_any_element(),
        None => div().child(label.to_owned()).into_any_element(),
    };
    div()
        .id(SharedString::from(id.to_owned()))
        .role(AccessibleRole::Group)
        .aria_label(label.to_owned())
        .w_full()
        .min_w_0()
        .min_h(px(SETTINGS_ROW_MIN_HEIGHT))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SETTINGS_ROW_CONTROL_GAP))
        .border_b_1()
        .border_color(rgb(GUIDE))
        .child(
            div()
                .flex_1()
                .max_w(px(BODY_MAX_WIDTH))
                .min_w_0()
                .flex()
                .flex_col()
                .py(px(SETTINGS_ROW_PADDING))
                .gap(px(SETTINGS_ROW_DESCRIPTION_GAP))
                .child(
                    row_text()
                        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                        .id(
                            if matches!(
                                label,
                                "Name"
                                    | "Agent"
                                    | "Model"
                                    | "Approval"
                                    | "Computer use"
                                    | "Description"
                                    | "Extra arguments (JSON)"
                            ) {
                                "field-label"
                            } else {
                                "row-label"
                            },
                        )
                        .role(AccessibleRole::Label)
                        .aria_label(label.to_owned())
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(SPACE_1))
                        .child(visible_label)
                        .children(title_extra)
                        .test_support(),
                )
                .when(!about.is_empty(), |left| {
                    left.child(
                        metadata(about.to_owned())
                            .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                            .id(if label == "Description" {
                                "description-hint"
                            } else {
                                "row-about"
                            })
                            .role(AccessibleRole::Label)
                            .aria_label(about.to_owned())
                            .test_support(),
                    )
                }),
        )
        .child(div().flex_none().child(control))
}

#[cfg(test)]
mod tests {
    #[test]
    fn headings_and_read_only_values_write_real_accesskit_properties() {
        use gpui_kit::{Element, IntoElement, Role};
        let heading = super::section("DAEMON").into_element();
        assert!(heading.id().is_some());
        assert_eq!(heading.a11y_role(), Some(Role::Heading));
        let mut node = gpui_kit::accesskit::Node::new(Role::Heading);
        heading.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("Daemon"));
        assert_eq!(node.level(), Some(2));
        let value = super::metadata("http://127.0.0.1:7420").into_element();
        assert_eq!(value.a11y_role(), Some(Role::Label));
        let mut node = gpui_kit::accesskit::Node::new(Role::Label);
        value.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("http://127.0.0.1:7420"));
        let source = super::source_tag("Codex", true).into_element();
        source.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("Codex profile, read only"));
    }
}
