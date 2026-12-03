use super::*;
use crate::settings::rows::{profile_action_button, profile_action_slot, profile_icon_button};
use std::time::Duration;

const NATIVE_NOTE: &str = "Edit native profiles in their agent's settings.";
pub(crate) const TREADLE_EMPTY: &str = "No Treadle profiles yet.";
pub(crate) const NATIVE_EMPTY: &str = "No native profiles found.";
pub(crate) const DESCRIPTION_HELP: &str = "Agents read this when choosing a profile for a task.";

impl Settings {
    pub(super) fn add_profile_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("add-profile")
            .outline()
            .text_size(px(UI_TEXT))
            .label("Add profile")
            .accessibility_label("Add profile")
            .h(px(SETTINGS_HEADER_HEIGHT))
            .px(px(SPACE_2))
            .icon(Icon::from(IconName::Plus).size(px(ICON)))
            .disabled(self.busy())
            .on_click(cx.listener(|view, _, window, cx| view.edit(None, window, cx)))
    }

    pub(super) fn profiles_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if let Some(editor) = &self.editor {
            return div().child(editor.clone());
        }
        if let Some(profile) = &self.native_detail {
            let copy_path = profile.config_path.clone();
            let reveal_path = profile.config_path.clone();
            return div()
                .child(source_tag(&profile.source, true))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_1))
                        .child(
                            metadata(profile.config_location().to_owned())
                                .id("native-config-path")
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .font_family("JetBrains Mono"),
                        )
                        .child(
                            profile_icon_button(
                                "native-copy-path".into(),
                                IconName::Copy,
                                "Copy path".into(),
                                "Copy path",
                            )
                            .disabled(copy_path.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(path) = &copy_path {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                }
                            }),
                        )
                        .child(
                            profile_icon_button(
                                "native-reveal-path".into(),
                                IconName::FolderOpen,
                                "Reveal in Finder".into(),
                                "Reveal in Finder",
                            )
                            .disabled(reveal_path.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(path) = &reveal_path {
                                    let expanded = path
                                        .strip_prefix("~/")
                                        .and_then(|relative| {
                                            std::env::var_os("HOME").map(|home| {
                                                std::path::PathBuf::from(home).join(relative)
                                            })
                                        })
                                        .unwrap_or_else(|| std::path::PathBuf::from(path));
                                    cx.reveal_path(&expanded);
                                }
                            }),
                        ),
                )
                .children(
                    [
                        ("Agent", profile.agent.clone()),
                        (
                            "Model",
                            profile
                                .model
                                .clone()
                                .unwrap_or_else(|| "Default model".into()),
                        ),
                        ("Approval", profile.approval.clone()),
                        ("Description", profile.about.clone()),
                    ]
                    .into_iter()
                    .map(|(label, value)| {
                        setting_row_labelled(label, label, "", metadata(value), None, None)
                            .when(label == "Description", |row| row.border_b_0())
                    }),
                );
        }
        let catalog = ProfileCatalog::new(self.profiles());
        let mut page = div().child(self.section("TREADLE"));
        if let Some(message) = catalog.treadle_empty() {
            page = page.child(
                metadata(message)
                    .id("treadle-profiles-empty")
                    .when(!self.section_matches("TREADLE"), |message| message.hidden()),
            );
        }
        let native_empty = catalog.native_empty();
        for profile in catalog.treadle {
            page = page.child(self.profile_row(profile, window, cx));
        }
        page = page.child(self.section("NATIVE")).child(
            metadata(NATIVE_NOTE)
                .id("native-profiles-note")
                .when(!self.section_matches("NATIVE"), |note| note.hidden()),
        );
        if let Some(message) = native_empty {
            page = page.child(
                metadata(message)
                    .id("native-profiles-empty")
                    .when(!self.section_matches("NATIVE"), |message| message.hidden()),
            );
        }
        for (source, profiles) in catalog.native {
            if !profiles
                .iter()
                .any(|profile| self.row_matches(&format!("profile-{}", profile.name)))
            {
                continue;
            }
            page = page.child(
                section_heading(source.clone())
                    .id(SharedString::from(format!("native-source-{source}")))
                    .role(AccessibleRole::Heading)
                    .aria_level(3)
                    .aria_label(source.clone())
                    .mt(px(SPACE_3)),
            );
            for profile in profiles {
                page = page.child(self.profile_row(profile, window, cx));
            }
        }
        page
    }

    fn profile_row(
        &mut self,
        profile: NativeProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = profile.name.clone();
        let edit = name.clone();
        let delete = name.clone();
        let custom = profile.editable();
        let confirming = self
            .profile_delete
            .as_ref()
            .is_some_and(|(pending, _)| pending == &name);
        let delete_reason = self.profile_delete_reason(&name);
        let row_name = name.clone();
        let (row_focus, delete_focus) = self
            .profile_focus
            .entry(format!("{}:{name}", self.draft.global))
            .or_insert_with(|| {
                let focus = cx.focus_handle().tab_stop(false);
                cx.on_focus_out(&focus, window, move |view, _, _, cx| {
                    if view
                        .profile_delete
                        .as_ref()
                        .is_some_and(|(name, _)| name == &row_name)
                    {
                        view.cancel_profile_delete(cx);
                    }
                })
                .detach();
                (focus, cx.focus_handle())
            })
            .clone();
        let action = if self.draft.global {
            None
        } else {
            match profile.source.as_str() {
                "global" => Some(("override", "Override for this project")),
                "override" => Some(("reset", "Reset to global")),
                "project" | "treadle" => Some(("move", "Move to Treadle (global)")),
                _ => None,
            }
        };
        let action_name = name.clone();
        let model = profile.model.as_deref().unwrap_or(if custom {
            "Default model"
        } else {
            "Unknown model"
        });
        let summary = profile_summary(&profile);
        let primary_end = (profile.agent.len()
            + profile
                .model
                .as_ref()
                .map_or(0, |model| " · ".len() + model.len()))
        .min(summary.len());
        let write_error = self.row_error(&format!("profile-{name}"));
        let error = self
            .profile_errors
            .get(&name)
            .map(String::as_str)
            .or(write_error.as_deref());
        div()
            .id(SharedString::from(format!("profile-{}", profile.name)))
            .anchor_scroll(
                self.row_anchors
                    .get(&format!("{:?}/profile-{}", self.page, profile.name))
                    .cloned(),
            )
            .when(
                !self.row_matches(&format!("profile-{}", profile.name)),
                |row| row.hidden(),
            )
            .role(AccessibleRole::Group)
            .aria_label(format!("Profile {}", profile.name))
            .test_support()
            .track_focus(&row_focus)
            .border_b_1()
            .when(self.last_row(&format!("profile-{}", profile.name)), |row| {
                row.border_b_0()
            })
            .border_color(rgb(GUIDE))
            .py(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .opacity(if profile.enabled { 1. } else { 0.75 })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .h(px(BODY_LINE_HEIGHT))
                                    .min_w_0()
                                    .child(
                                        row_text()
                                            .id(SharedString::from(format!(
                                                "profile-name-{}",
                                                profile.name
                                            )))
                                            .role(AccessibleRole::Label)
                                            .aria_label(profile.name.clone())
                                            .test_support()
                                            .font_weight(FontWeight::MEDIUM)
                                            .flex_shrink(1.)
                                            .text_ellipsis()
                                            .child(profile_display_name(&profile)),
                                    )
                                    .children(error.map(|error| {
                                        error_mark(
                                            format!("profile-error-{}", profile.name),
                                            error.to_owned(),
                                        )
                                    }))
                                    .child(
                                        source_tag(
                                            if custom { &profile.source } else { "native" },
                                            !custom,
                                        )
                                        .id(SharedString::from(format!(
                                            "profile-source-{}",
                                            profile.name
                                        )))
                                        .when(
                                            !custom,
                                            |tag| {
                                                tag.tooltip(move |_, cx| {
                                                    gpui_cn::Tooltip::build("Native, read only", cx)
                                                })
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "profile-recipe-{}",
                                        profile.name
                                    )))
                                    .role(AccessibleRole::Label)
                                    .aria_label(format!(
                                        "Agent {}, model {model}, approval {}",
                                        profile.agent, profile.approval
                                    ))
                                    .test_support()
                                    .relative()
                                    .min_w_0()
                                    .h(px(18.))
                                    .line_height(px(18.))
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(rgb(MUTED))
                                    .text_ellipsis()
                                    .tooltip({
                                        let summary = crate::short_text::clip(
                                            &summary,
                                            crate::short_text::Limit::Tooltip,
                                        );
                                        move |_, cx| gpui_cn::Tooltip::build(summary.clone(), cx)
                                    })
                                    .child(StyledText::new(summary).with_highlights([(
                                        0..primary_end,
                                        HighlightStyle {
                                            color: Some(rgb(TEXT).into()),
                                            ..Default::default()
                                        },
                                    )]))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "profile-description-{}",
                                                profile.name
                                            )))
                                            .role(AccessibleRole::Label)
                                            .aria_label(if profile.about.is_empty() {
                                                "No description".into()
                                            } else {
                                                profile.about.clone()
                                            })
                                            .test_support()
                                            .absolute()
                                            .inset_0(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .flex_none()
                            .child(profile_action_slot().when_some(
                                action,
                                |slot, (action, label)| {
                                    slot.child(
                                        profile_icon_button(
                                            format!("profile-scope-action-{}", profile.name),
                                            match action {
                                                "override" => IconName::CopyPlus,
                                                "reset" => IconName::Undo,
                                                _ => IconName::ArrowUpToLine,
                                            },
                                            format!("{label}: {action_name}"),
                                            label,
                                        )
                                        .disabled(self.busy())
                                        .on_click(
                                            cx.listener(move |view, _, window, cx| {
                                                view.profile_operation(&action_name, action, cx);
                                                if action == "override" {
                                                    view.edit(
                                                        Some(action_name.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        ),
                                    )
                                },
                            ))
                            .child(
                                profile_action_slot().child(
                                    profile_icon_button(
                                        format!("edit-{}", profile.name),
                                        if custom {
                                            IconName::SlidersHorizontal
                                        } else {
                                            IconName::Eye
                                        },
                                        format!(
                                            "Configure profile {}{}",
                                            profile.name,
                                            if custom { "" } else { ", read only" }
                                        ),
                                        if custom {
                                            "Configure"
                                        } else {
                                            "View (read only)"
                                        },
                                    )
                                    .disabled(self.busy())
                                    .on_click(cx.listener(
                                        move |view, _, window, cx| {
                                            view.edit(Some(edit.clone()), window, cx)
                                        },
                                    )),
                                ),
                            )
                            .child(profile_action_slot().when(
                                custom && (self.draft.global || profile.source == "project"),
                                |slot| {
                                    let label = if confirming {
                                        format!("Confirm delete profile {}", profile.name)
                                    } else if let Some(reason) = delete_reason {
                                        format!("Delete profile {}: {reason}", profile.name)
                                    } else {
                                        format!("Delete profile {}", profile.name)
                                    };
                                    let tooltip = delete_reason.unwrap_or(if confirming {
                                        "Confirm delete"
                                    } else {
                                        "Delete"
                                    });
                                    let button = if confirming {
                                        profile_action_button(
                                            format!("delete-{}", profile.name),
                                            label,
                                            tooltip,
                                        )
                                        .label("Delete")
                                        .w(px(64.))
                                        .px(px(SPACE_2))
                                        .text_size(px(SMALL_TEXT))
                                        .text_color(rgb(RED))
                                    } else {
                                        profile_icon_button(
                                            format!("delete-{}", profile.name),
                                            IconName::Trash,
                                            label,
                                            tooltip,
                                        )
                                    };
                                    slot.when(confirming, |slot| {
                                        slot.w(px(64.)).on_mouse_down_out(cx.listener(
                                            |view, _, _, cx| {
                                                view.cancel_profile_delete(cx);
                                            },
                                        ))
                                    })
                                    .child(
                                        button
                                            .track_focus(&delete_focus)
                                            .disabled(delete_reason.is_some())
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                delete_focus.focus(window, cx);
                                                view.request_profile_delete(&delete, cx);
                                            })),
                                    )
                                },
                            ))
                            .child(
                                Switch::new(SharedString::from(format!("enable-{}", profile.name)))
                                    .checked(profile.enabled)
                                    .accessibility_label(format!("Enable profile {}", profile.name))
                                    .disabled(self.busy() || self.editor.is_some())
                                    .on_change(cx.listener(move |view, checked, _, cx| {
                                        view.toggle_profile(&name, *checked, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn profile_summary(profile: &NativeProfile) -> String {
    let model = profile.model.as_deref().unwrap_or(if profile.editable() {
        "Default model"
    } else {
        "Unknown model"
    });
    let mut summary = format!("{} · {model} · {}", profile.agent, profile.approval);
    if !profile.about.is_empty() {
        summary.push_str(" · ");
        summary.push_str(&crate::short_text::clip(
            &profile.about,
            crate::short_text::Limit::Row,
        ));
    }
    crate::short_text::clip(&summary, crate::short_text::Limit::Row)
}

struct ProfileCatalog {
    treadle: Vec<NativeProfile>,
    native: BTreeMap<String, Vec<NativeProfile>>,
}

impl ProfileCatalog {
    fn new(profiles: Vec<NativeProfile>) -> Self {
        let mut catalog = Self {
            treadle: Vec::new(),
            native: BTreeMap::new(),
        };
        for profile in profiles {
            if profile.editable() {
                catalog.treadle.push(profile);
            } else {
                catalog
                    .native
                    .entry(
                        profile
                            .native_source
                            .clone()
                            .unwrap_or_else(|| profile.source.clone()),
                    )
                    .or_default()
                    .push(profile);
            }
        }
        catalog
    }

    fn treadle_empty(&self) -> Option<&'static str> {
        self.treadle.is_empty().then_some(pages::TREADLE_EMPTY)
    }

    fn native_empty(&self) -> Option<&'static str> {
        self.native.is_empty().then_some(pages::NATIVE_EMPTY)
    }
}

pub(crate) fn profile_display_name(profile: &NativeProfile) -> String {
    profile
        .name
        .strip_prefix(&format!(
            "{}:",
            profile.native_source.as_deref().unwrap_or(&profile.source)
        ))
        .unwrap_or(&profile.name)
        .to_owned()
}

impl Settings {
    fn profile_delete_reason(&self, _name: &str) -> Option<&'static str> {
        delete_reason(self.busy(), self.editor.is_some())
    }

    pub(super) fn cancel_profile_delete(&mut self, cx: &mut Context<Self>) -> bool {
        let cancelled = self.profile_delete.take().is_some();
        if cancelled {
            cx.notify();
        }
        cancelled
    }

    fn request_profile_delete(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.profile_delete_reason(name).is_some() {
            self.cancel_profile_delete(cx);
            return;
        }
        if self
            .profile_delete
            .as_ref()
            .is_some_and(|(pending, started)| {
                pending == name && started.elapsed() < Duration::from_secs(4)
            })
        {
            self.cancel_profile_delete(cx);
            self.delete_profile(name, cx);
            return;
        }
        let pending = (name.to_owned(), Instant::now());
        self.profile_delete = Some(pending.clone());
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = view.update(cx, |view, cx| {
                if view.profile_delete.as_ref() == Some(&pending) {
                    view.cancel_profile_delete(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_profile(&mut self, name: &str, enabled: bool, cx: &mut Context<Self>) {
        match self.draft.set_profile_enabled(name, enabled) {
            Ok(()) => {
                self.profile_errors.remove(name);
                self.rebuild_reviewer(cx);
                self.commit(&format!("profile-{name}"), cx);
            }
            Err(reason) => {
                self.profile_errors.insert(name.into(), reason.into());
            }
        }
        cx.notify();
    }

    fn delete_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.profile_delete_reason(name).is_none() {
            self.draft.profiles.remove(name);
            self.profile_errors.remove(name);
            self.rebuild_reviewer(cx);
            self.commit(&format!("profile-{name}"), cx);
        }
        cx.notify();
    }

    fn profile_operation(&mut self, name: &str, action: &str, cx: &mut Context<Self>) {
        let row = format!("profile-{name}");
        match action {
            "override" => self.writer.operation(
                &self.endpoint,
                false,
                &row,
                Some(vec!["profiles".into(), name.into()]),
                Some(serde_json::json!({})),
                None,
            ),
            "reset" => self.writer.operation(
                &self.endpoint,
                false,
                &row,
                Some(vec!["profiles".into(), name.into()]),
                None,
                None,
            ),
            "move" => {
                self.writer
                    .operation(&self.endpoint, false, &row, None, None, Some(name.into()))
            }
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn edit(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(profile) = self
            .profiles()
            .into_iter()
            .find(|profile| Some(&profile.name) == name.as_ref() && !profile.editable())
        {
            self.native_detail = Some(profile);
            self.editor = None;
            cx.notify();
            return;
        }
        self.native_detail = None;
        let profile = name
            .as_ref()
            .and_then(|name| self.draft.profiles.get(name))
            .cloned()
            .unwrap_or(Profile {
                agent: "claude".into(),
                approval: ask(),
                ..Default::default()
            });
        let editor = cx.new(|cx| {
            let mut editor = ProfileEditor::new(
                name,
                profile,
                self.models.clone(),
                self.models_error.clone(),
                self.draft.allow_yolo,
                window,
                cx,
            );
            editor.set_scope(&self.draft);
            editor.set_agents(&self.agents, window, cx);
            editor
        });
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&editor, |view, editor, event, cx| {
            match event {
                ProfileEdit::Reset { name, field } => {
                    let row = format!("profile-reset:{name}:{field}");
                    view.profile_changes
                        .insert(row.clone(), (Some(name.clone()), name.clone(), *field));
                    view.writer.operation(
                        &view.endpoint,
                        false,
                        &row,
                        Some(vec!["profiles".into(), name.clone(), (*field).into()]),
                        None,
                        None,
                    );
                }
                ProfileEdit::Apply {
                    old,
                    name,
                    profile,
                    field,
                } => {
                    if let Some(error) =
                        profile_name_error(name, old.as_deref(), &view.draft.profiles)
                    {
                        editor.update(cx, |editor, cx| {
                            editor.name_error = Some(error.into());
                            cx.notify();
                        });
                        return;
                    }
                    if let Some(old) = old {
                        view.draft.profiles.remove(old);
                        if old != name {
                            if view.draft.review.profile.as_ref() == Some(old) {
                                view.draft.review.profile = Some(name.clone());
                            }
                            for disabled in &mut view.draft.disabled_profiles {
                                if disabled == old {
                                    *disabled = name.clone();
                                }
                            }
                        }
                    }
                    view.draft.profiles.insert(name.clone(), profile.clone());
                    editor.update(cx, |editor, cx| {
                        editor.old = Some(name.clone());
                        editor.original = profile.clone();
                        editor.name_error = None;
                        cx.notify();
                    });
                    view.rebuild_reviewer(cx);
                    let row = format!("profile:{name}:{field}");
                    view.profile_changes
                        .insert(row.clone(), (old.clone(), name.clone(), *field));
                    view.commit(&row, cx);
                }
            }
            cx.notify();
        })
        .detach();
        self.editor = Some(editor);
        cx.notify();
    }
}

pub(in crate::settings) fn delete_reason(loading: bool, editing: bool) -> Option<&'static str> {
    if loading {
        Some("Settings loading")
    } else if editing {
        Some("Close the editor first")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt;

    fn window(cx: &mut TestAppContext) -> (WindowHandle<gpui_kit::base::Root>, Entity<Settings>) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:1").unwrap();
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut settings = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = Settings::new(endpoint, window, cx);
                view.load_generation = 1;
                view.project_available = true;
                view.draft = serde_json::from_value(serde_json::json!({
                    "profiles": {
                        "alpha": {"agent":"codex", "model":"model-one", "approval":"ask", "about":"A long description for the compact profile row"},
                        "beta": {"agent":"claude", "approval":"auto"}
                    }
                })).unwrap();
                view.baseline = Some(view.draft.clone());
                view.presented = view.draft.clone();
                view.native = serde_json::from_value(serde_json::json!([
                    {"name":"codex:native", "source":"codex", "agent":"codex", "approval":"ask", "about":"Native recipe", "config_path":"/fixture/.codex/config.toml"}
                ])).unwrap();
                view
            });
            settings = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        (window, settings.unwrap())
    }

    #[gpui_kit::test]
    fn rows_are_two_lines_with_aligned_visible_actions_and_stable_labels(cx: &mut TestAppContext) {
        let (window, settings) = window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for name in ["alpha", "beta", "codex:native"] {
                let row = window.find(SharedString::from(format!("profile-{name}")));
                assert!(row.bounds().size.height <= px(56.), "{row:?}");
                assert!(row.bounds().size.height >= px(54.));
                let configure = window.find(SharedString::from(format!("edit-{name}")));
                assert_eq!(configure.bounds().size, size(px(28.), px(28.)));
                assert!(configure.visible());
                assert_eq!(
                    configure.label(),
                    Some(
                        format!(
                            "Configure profile {name}{}",
                            if name == "codex:native" {
                                ", read only"
                            } else {
                                ""
                            }
                        )
                        .as_str()
                    )
                );
                assert_eq!(
                    configure.bounds().origin.x,
                    window.find("edit-alpha").bounds().origin.x
                );
                assert_eq!(
                    window
                        .find(SharedString::from(format!("enable-{name}")))
                        .label(),
                    Some(format!("Enable profile {name}").as_str())
                );
            }
            assert_eq!(
                window.find("profile-recipe-alpha").label(),
                Some("Agent codex, model model-one, approval ask")
            );
            assert_eq!(
                window.find("profile-description-alpha").label(),
                Some("A long description for the compact profile row")
            );
            assert_eq!(
                window.find("profile-scope-action-alpha").label(),
                Some("Move to Treadle (global): alpha")
            );
            assert_eq!(
                window.find("delete-alpha").label(),
                Some("Delete profile alpha")
            );
            assert_ne!(window.find("delete-beta").disabled(), Some(true));
        })
        .unwrap();
        cx.update_window(window.into(), |_, _, cx| {
            let view = settings.read(cx);
            assert!(view.draft.profiles.contains_key("beta"));
            assert!(view.profile_delete.is_none());
            assert!(view.profile_errors.is_empty());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn delete_requires_two_activations_and_cancels_on_escape_outside_blur_and_timeout(
        cx: &mut TestAppContext,
    ) {
        let (window, settings) = window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let switch_x = window.find("enable-alpha").bounds().origin.x;
            window.click("delete-alpha", cx);
            assert!(settings.read(cx).draft.profiles.contains_key("alpha"));
            assert_eq!(
                window.find("delete-alpha").label(),
                Some("Confirm delete profile alpha")
            );
            assert_eq!(window.find("delete-alpha").bounds().size.height, px(28.));
            assert_eq!(window.find("enable-alpha").bounds().origin.x, switch_x);
            window.press("escape", cx);
            assert!(settings.read(cx).profile_delete.is_none());
            window.click("delete-alpha", cx);
            window.click("profile-recipe-beta", cx);
            assert!(settings.read(cx).profile_delete.is_none());
            window.click("delete-alpha", cx);
            window.press("tab", cx);
            assert_eq!(window.find("enable-alpha").focused(), Some(true));
            assert!(
                settings.read(cx).profile_delete.is_some(),
                "focus within row retains confirmation"
            );
            window.press("tab", cx);
            assert_eq!(
                window.find("profile-scope-action-beta").focused(),
                Some(true)
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            assert!(
                settings.read(cx).profile_delete.is_none(),
                "focus leaving row cancels"
            );
            window.click("delete-alpha", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            assert!(settings.read(cx).profile_delete.is_none());
            window.render_frame(cx);
            window.press("space", cx);
            assert!(settings.read(cx).draft.profiles.contains_key("alpha"));
            assert!(settings.read(cx).profile_delete.is_some());
            window.press("enter", cx);
            assert!(!settings.read(cx).draft.profiles.contains_key("alpha"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn profile_search_retains_row_ids_and_scroll_anchors(cx: &mut TestAppContext) {
        let (window, settings) = window(cx);
        cx.update_window(window.into(), |_, window, cx| {
            settings.update(cx, |view, cx| {
                view.query = "alpha".into();
                view.search_changed(window, cx);
                assert!(view.row_matches("profile-alpha"));
                assert!(!view.row_matches("profile-beta"));
                assert!(view.row_anchors.contains_key("Profiles/profile-alpha"));
                assert!(view.last_row("profile-alpha"));
            });
            window.render_frame(cx);
            assert!(window.find("profile-alpha").visible());
            assert!(!window.find("profile-beta").visible());
        })
        .unwrap();
    }

    #[test]
    fn metadata_includes_approval_and_omits_empty_description_separator() {
        let mut profile: NativeProfile = serde_json::from_value(serde_json::json!({
            "name":"local", "source":"project", "agent":"codex", "approval":"ask", "about":""
        }))
        .unwrap();
        assert_eq!(profile_summary(&profile), "codex · Default model · ask");
        profile.source = "codex".into();
        assert_eq!(profile_summary(&profile), "codex · Unknown model · ask");
        profile.model = Some("custom".into());
        profile.about = "Profile description".into();
        assert_eq!(
            profile_summary(&profile),
            "codex · custom · ask · Profile description"
        );
        profile.about = "First line\nSecond line".into();
        assert_eq!(
            profile_summary(&profile),
            "codex · custom · ask · First line"
        );
    }

    #[test]
    fn catalog_sections_group_sources_and_have_independent_empty_states() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "profiles": {"local": {"agent": "claude"}}
        }))
        .unwrap();
        let native: Vec<NativeProfile> = serde_json::from_value(serde_json::json!([
            {"name":"codex:fast", "source":"codex", "agent":"codex", "approval":"ask", "about":"", "config_path":"~/.codex/fast.config.toml"},
            {"name":"smith:code", "source":"smith", "agent":"smith", "approval":"ask", "about":"", "config_path":"~/.smith/config.toml"},
            {"name":"future:build", "source":"future", "agent":"codex", "approval":"ask", "about":""}
        ])).unwrap();
        let split = super::ProfileCatalog::new(config.profile_catalog(&native));
        assert_eq!(split.treadle.len(), 1);
        assert!(split.treadle[0].editable());
        assert_eq!(
            split.native.keys().map(String::as_str).collect::<Vec<_>>(),
            ["codex", "future", "smith"]
        );
        for profiles in split.native.values() {
            assert!(profiles.iter().all(|profile| !profile.editable()));
        }
        assert_eq!(
            split.native["codex"][0].config_location(),
            "~/.codex/fast.config.toml"
        );
        assert_eq!(
            split.native["smith"][0].config_location(),
            "~/.smith/config.toml"
        );
        assert_eq!(
            split.native["future"][0].config_location(),
            "Config path unavailable"
        );
        assert_eq!(split.treadle_empty(), None);
        assert_eq!(split.native_empty(), None);
        let only_native = super::ProfileCatalog::new(Config::default().profile_catalog(&native));
        assert_eq!(
            only_native.treadle_empty(),
            Some("No Treadle profiles yet.")
        );
        assert_eq!(only_native.native_empty(), None);
        let only_treadle = super::ProfileCatalog::new(config.profile_catalog(&[]));
        assert_eq!(only_treadle.treadle_empty(), None);
        assert_eq!(
            only_treadle.native_empty(),
            Some("No native profiles found.")
        );
        let empty = super::ProfileCatalog::new(Vec::new());
        assert!(empty.treadle_empty().is_some() && empty.native_empty().is_some());
    }
}
