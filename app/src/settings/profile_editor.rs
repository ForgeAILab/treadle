use super::*;

pub(super) fn profile_name_error(
    name: &str,
    old: Option<&str>,
    profiles: &BTreeMap<String, Profile>,
) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("Enter a profile name.")
    } else if name.starts_with("codex:") || name.starts_with("smith:") {
        Some("Names cannot start with codex: or smith:.")
    } else if name != name.trim() || name.chars().any(char::is_control) {
        Some("Remove spaces at the ends and any control characters.")
    } else if old != Some(name) && profiles.contains_key(name) {
        Some("A profile already has this name")
    } else {
        None
    }
}

fn agent_choices(agents: &[crate::daemon::AgentChoice], selected: &str) -> Vec<SelectItem<String>> {
    let mut names: Vec<_> = agents
        .iter()
        .map(|agent| {
            SelectItem::new(
                agent.name.clone(),
                if agent.installed {
                    agent.label.clone()
                } else {
                    format!("{} (not installed)", agent.label)
                },
            )
        })
        .collect();
    if !agents.iter().any(|agent| agent.name == selected) {
        names.push(SelectItem::new(
            selected.to_string(),
            format!("{selected} (not installed)"),
        ));
    }
    names
}

pub(super) enum ProfileEdit {
    Reset {
        name: String,
        field: &'static str,
    },
    Apply {
        field: &'static str,
        old: Option<String>,
        name: String,
        profile: Profile,
    },
}
pub(super) struct ProfileEditor {
    inherited: Option<Profile>,
    overridden: BTreeSet<String>,
    pub(super) old: Option<String>,
    pub(super) original: Profile,
    pub(super) name: Entity<InputState>,
    model: Entity<InputState>,
    pub(super) suggestions: Entity<SelectState<String>>,
    models: Models,
    models_error: Option<String>,
    args: Entity<InputState>,
    pub(super) about: Entity<TextareaState>,
    pub(super) agent: Entity<SelectState<String>>,
    pub(super) approval: Entity<SelectState<String>>,
    plan_approval: Entity<SelectState<String>>,
    human_review: Entity<SelectState<String>>,
    pub(super) allow_yolo: bool,
    computer_use: bool,
    advanced: bool,
    pub(super) name_error: Option<String>,
    args_error: Option<String>,
    pub(super) write_errors: BTreeMap<String, String>,
}
impl EventEmitter<ProfileEdit> for ProfileEditor {}

fn profile_model(agent: &str, value: &str) -> Result<Option<String>, &'static str> {
    let value: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    if agent == "shell" || value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

impl ProfileEditor {
    pub(super) fn set_agents(
        &mut self,
        agents: &[crate::daemon::AgentChoice],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .agent
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_else(|| self.original.agent.clone());
        self.agent = Self::agent_picker(agents, selected, window, cx);
    }

    fn agent_picker(
        agents: &[crate::daemon::AgentChoice],
        selected: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SelectState<String>> {
        let agent = cx.new(|cx| {
            SelectState::new(agent_choices(agents, &selected), cx)
                .with_selected([selected])
                .with_row_height(px(28.))
        });
        cx.subscribe_in(&agent, window, |view, _, event, window, cx| {
            if let SelectEvent::Changed(values) = event {
                let agent = values.first().map(String::as_str).unwrap_or("claude");
                view.model
                    .update(cx, |input, cx| input.set_value("", window, cx));
                view.suggestions =
                    Self::model_picker(&view.models, agent, String::new(), window, cx);
                view.apply("agent", cx);
            }
        })
        .detach();
        agent
    }
    pub(super) fn set_scope(&mut self, config: &Config) {
        self.inherited = None;
        self.overridden.clear();
        if !config.global
            && let Some(name) = &self.old
            && config.profile_source(name) != "project"
            && let Some(layers) = &config.layers
        {
            self.inherited =
                serde_json::from_value(layers.global_effective["profiles"][name].clone()).ok();
            if self.inherited.is_some()
                && let Some(fields) = layers.project["profiles"][name].as_object()
            {
                self.overridden.extend(fields.keys().cloned());
            }
        }
    }
    fn field(
        &self,
        key: &'static str,
        label: &str,
        control: impl IntoElement,
        state: Option<&Entity<InputState>>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let default = Profile {
            agent: "claude".into(),
            approval: ask(),
            ..Default::default()
        };
        let changed = if self.inherited.is_some() {
            self.overridden.contains(key)
        } else {
            match key {
                "agent" => self.original.agent != default.agent,
                "model" => self.original.model != default.model,
                "approval" => self.original.approval != default.approval,
                "about" => self.original.about != default.about,
                "args" => self.original.args != default.args,
                "computer_use" => self.original.computer_use,
                "review" => self
                    .original
                    .extra
                    .get("review")
                    .and_then(|review| review.get("human"))
                    .is_some(),
                "approve_plan" => self
                    .original
                    .extra
                    .get("approve_plan")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| v != "inherit"),
                _ => false,
            }
        };
        let reset = changed.then(|| {
            Button::new(SharedString::from(format!("reset-profile-{key}")))
                .ghost()
                .icon(gpui_cn::Icon::from(gpui_kit::assets::IconName::Undo).size(px(ICON)))
                .accessibility_label(format!(
                    "Reset profile {label} to {}",
                    if self.inherited.is_some() {
                        "global"
                    } else {
                        "default"
                    }
                ))
                .h(px(SETTINGS_RESET_SIZE))
                .w(px(SETTINGS_RESET_SIZE))
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.inherited.is_some()
                        && let Some(name) = &view.old
                    {
                        cx.emit(ProfileEdit::Reset {
                            name: name.clone(),
                            field: key,
                        });
                        return;
                    }
                    let original = view.original.clone();
                    view.sync_field(default.clone(), view.old.clone(), key, window, cx);
                    view.original = original;
                    view.apply(key, cx);
                }))
                .into_any_element()
        });
        let reset = reset.map(|reset| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_1))
                .child(reset)
                .when(self.inherited.is_some(), |row| {
                    row.child(metadata("Set for this project").text_size(px(DETAIL_TEXT)))
                })
                .into_any_element()
        });
        let error = error.or_else(|| self.write_errors.get(key).map(String::as_str));
        // The ⚠ follows the label, before the reset. Model also shows a
        // failed model listing, which leaves the field itself valid.
        let marks: Vec<_> = error
            .map(|error| error_mark(format!("error-{label}"), error.to_owned()))
            .into_iter()
            .chain(
                (key == "model")
                    .then(|| self.models_error.clone())
                    .flatten()
                    .map(|error| error_mark("model-load-error", error)),
            )
            .collect();
        let reset = if marks.is_empty() {
            reset
        } else {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(marks)
                    .children(reset)
                    .into_any_element(),
            )
        };
        div()
            .id(SharedString::from(format!("field-{label}")))
            .role(AccessibleRole::Group)
            .aria_label(label.to_owned())
            .w_full()
            .min_w_0()
            .child(
                setting_row_labelled(
                    label,
                    label,
                    if key == "about" {
                        pages::DESCRIPTION_HELP
                    } else {
                        ""
                    },
                    div()
                        .when(
                            !matches!(key, "agent" | "approval" | "computer_use" | "model"),
                            |control| {
                                control.w(px(if key == "about" {
                                    280.
                                } else {
                                    SETTINGS_SELECT_WIDTH
                                }))
                            },
                        )
                        .min_w_0()
                        .child(error_frame(control, error.is_some())),
                    state,
                    reset,
                )
                .when(key == "args" || (key == "about" && !self.advanced), |row| {
                    row.border_b_0()
                }),
            )
    }
    pub(super) fn sync_field(
        &mut self,
        profile: Profile,
        name: Option<String>,
        field: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match field {
            "review" => self.human_review.update(cx, |state, cx| {
                state.set_selected(
                    [profile
                        .extra
                        .get("review")
                        .and_then(|review| review.get("human"))
                        .and_then(|value| value.as_str())
                        .unwrap_or("inherit")
                        .to_owned()],
                    cx,
                )
            }),
            "approve_plan" => self.plan_approval.update(cx, |state, cx| {
                state.set_selected(
                    [profile
                        .extra
                        .get("approve_plan")
                        .and_then(|v| v.as_str())
                        .unwrap_or("inherit")
                        .to_string()],
                    cx,
                )
            }),
            "name" => self.name.update(cx, |input, cx| {
                input.set_value(name.unwrap_or_default(), window, cx)
            }),
            "model" => {
                self.model.update(cx, |input, cx| {
                    input.set_value(profile.model.clone().unwrap_or_default(), window, cx)
                });
                self.suggestions = Self::model_picker(
                    &self.models,
                    &profile.agent,
                    profile.model.clone().unwrap_or_default(),
                    window,
                    cx,
                );
            }
            "args" => self.args.update(cx, |input, cx| {
                input.set_value(serde_json::to_string(&profile.args).unwrap(), window, cx)
            }),
            "about" => self.about.update(cx, |input, cx| {
                input.set_value(profile.about.clone(), window, cx)
            }),
            "agent" => {
                self.agent.update(cx, |select, cx| {
                    select.set_selected([profile.agent.clone()], cx)
                });
                self.model.update(cx, |input, cx| {
                    input.set_value(profile.model.clone().unwrap_or_default(), window, cx)
                });
            }
            "approval" => self.approval.update(cx, |select, cx| {
                select.set_selected([profile.approval.clone()], cx)
            }),
            "computer_use" => self.computer_use = profile.computer_use,
            _ => {}
        }
        self.original = profile;
    }
    pub(super) fn new(
        old: Option<String>,
        profile: Profile,
        models: Models,
        models_error: Option<String>,
        allow_yolo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = profile.clone();
        let name =
            cx.new(|cx| InputState::new(window, cx).default_value(old.clone().unwrap_or_default()));
        name.update(cx, |input, cx| input.focus(window, cx));
        let model = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Default")
                .default_value(profile.model.clone().unwrap_or_default())
        });
        let suggestions = Self::model_picker(
            &models,
            &profile.agent,
            profile.model.clone().unwrap_or_default(),
            window,
            cx,
        );
        let args = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(serde_json::to_string(&profile.args).unwrap_or_else(|_| "[]".into()))
        });
        let about = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 5)
                .default_value(profile.about)
        });
        let agent = Self::agent_picker(&[], profile.agent, window, cx);
        let human_review = cx.new(|cx| {
            SelectState::new(
                [
                    ("inherit", "Use project setting"),
                    ("off", "Off"),
                    ("after_agent", "After agent review"),
                    ("instead_of_agent", "Instead of agent review"),
                ]
                .map(|(value, label)| SelectItem::new(value.to_string(), label)),
                cx,
            )
            .with_selected([original
                .extra
                .get("review")
                .and_then(|review| review.get("human"))
                .and_then(|value| value.as_str())
                .unwrap_or("inherit")
                .to_owned()])
        });
        cx.subscribe(&human_review, |view, _, event, cx| {
            if matches!(event, SelectEvent::Changed(_)) {
                view.apply("review", cx);
            }
        })
        .detach();
        let plan_approval = cx.new(|cx| {
            SelectState::new(
                [
                    ("inherit", "Use project setting"),
                    ("on", "Always ask"),
                    ("off", "Start without asking"),
                ]
                .map(|(value, label)| SelectItem::new(value.to_string(), label)),
                cx,
            )
            .with_selected([profile
                .extra
                .get("approve_plan")
                .and_then(|v| v.as_str())
                .unwrap_or("inherit")
                .to_string()])
        });
        cx.subscribe(&plan_approval, |view, _, event, cx| {
            if matches!(event, SelectEvent::Changed(_)) {
                view.apply("approve_plan", cx);
            }
        })
        .detach();
        let approval = cx.new(|cx| {
            SelectState::new(
                ["ask", "auto", "yolo"].map(|value| SelectItem::new(value.to_string(), value)),
                cx,
            )
            .with_selected([profile.approval])
            .with_row_height(px(28.))
        });
        cx.subscribe(&approval, |view, _, event, cx| {
            if matches!(event, SelectEvent::Changed(_)) {
                view.apply("approval", cx);
            }
        })
        .detach();
        cx.subscribe_in(&name, window, |view, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let value = input.read(cx).value().trim().to_owned();
                input.update(cx, |input, cx| input.set_value(value, window, cx));
                view.apply("name", cx);
            }
            if matches!(event, InputEvent::Change) {
                view.name_error = None;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&args, |view, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.apply("args", cx);
            }
            if matches!(event, InputEvent::Change) {
                view.args_error = None;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&model, window, |view, input, event, window, cx| {
            let value = input.read(cx).value();
            let clean: String = value
                .chars()
                .filter(|c| !c.is_whitespace() && !c.is_control())
                .collect();
            if value.as_str() != clean {
                input.update(cx, |input, cx| input.set_value(clean, window, cx));
            }
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.apply("model", cx);
            }
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&about, |view, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.apply("about", cx);
            }
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            old,
            inherited: None,
            overridden: BTreeSet::new(),
            computer_use: original.computer_use,
            original,
            name,
            model,
            suggestions,
            models,
            models_error,
            args,
            about,
            agent,
            approval,
            plan_approval,
            human_review,
            allow_yolo,
            advanced: false,
            name_error: None,
            args_error: None,
            write_errors: BTreeMap::new(),
        }
    }

    fn model_picker(
        models: &Models,
        agent: &str,
        selected: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SelectState<String>> {
        let state = cx.new(|cx| {
            crate::picker::Combobox::state(
                models
                    .for_agent(agent)
                    .iter()
                    .map(|model| SelectItem::new(model.clone(), model.clone())),
                selected,
                "Search models or enter an ID…",
                true,
                window,
                cx,
            )
        });
        cx.subscribe_in(&state, window, |view, _, event, window, cx| {
            if let SelectEvent::Changed(values) = event
                && let Some(value) = values.first()
            {
                view.model
                    .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                view.apply("model", cx);
            }
        })
        .detach();
        state
    }

    fn agent(&self, cx: &App) -> String {
        self.agent
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_else(|| "claude".into())
    }

    fn apply(&mut self, field: &'static str, cx: &mut Context<Self>) {
        let mut profile = self.original.clone();
        match field {
            "review" => {
                let mut policy = match profile.extra.remove("review") {
                    Some(serde_json::Value::Bool(enabled)) => {
                        serde_json::json!({"enabled":enabled})
                    }
                    Some(value) if value.is_object() => value,
                    _ => serde_json::json!({}),
                };
                let mode = self
                    .human_review
                    .read(cx)
                    .selected_value()
                    .map(String::as_str)
                    .unwrap_or("inherit");
                if mode == "inherit" {
                    policy.as_object_mut().unwrap().remove("human");
                } else {
                    policy["human"] = serde_json::json!(mode);
                }
                if !policy.as_object().unwrap().is_empty() {
                    profile.extra.insert("review".into(), policy);
                }
            }
            "approve_plan" => {
                profile.extra.insert(
                    "approve_plan".into(),
                    serde_json::json!(
                        self.plan_approval
                            .read(cx)
                            .selected_value()
                            .map(String::as_str)
                            .unwrap_or("inherit")
                    ),
                );
            }
            "name" => {}
            "agent" => {
                profile.agent = self.agent(cx);
                profile.model = None;
            }
            "model" => match profile_model(&self.agent(cx), self.model.read(cx).value().as_str()) {
                Ok(model) => profile.model = model,
                Err(_) => {
                    cx.notify();
                    return;
                }
            },
            "approval" => {
                profile.approval = self
                    .approval
                    .read(cx)
                    .selected_value()
                    .cloned()
                    .unwrap_or_else(ask)
            }
            "about" => profile.about = self.about.read(cx).value().to_string(),
            "computer_use" => profile.computer_use = self.computer_use,
            "args" => {
                match serde_json::from_str::<Vec<String>>(self.args.read(cx).value().as_str()) {
                    Ok(args) if args.iter().all(|arg| !arg.contains('\0')) => profile.args = args,
                    _ => {
                        self.args_error =
                            Some("Enter a JSON array of strings without null characters.".into());
                        cx.notify();
                        return;
                    }
                }
            }
            _ => return,
        }
        let name = if field == "name" || self.old.is_none() {
            self.name.read(cx).value().trim().to_string()
        } else {
            self.old.clone().unwrap()
        };
        if self.old.as_ref() == Some(&name) && profile == self.original {
            return;
        }
        self.write_errors.remove(field);
        cx.emit(ProfileEdit::Apply {
            field,
            old: self.old.clone(),
            name,
            profile,
        });
    }
}

impl Render for ProfileEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self.agent(cx);
        let shell = agent == "shell";
        let model_error = profile_model(&agent, self.model.read(cx).value().as_str()).err();
        let model_input = settings_select(
            "profile-model",
            &self.suggestions,
            "Default",
            "Model ID for profile",
            false,
        );
        let agent_select = settings_select(
            "profile-agent",
            &self.agent,
            "Agent",
            "Agent for profile",
            false,
        );
        let approval = settings_select(
            "profile-approval",
            &self.approval,
            "Approval",
            "Approval for profile",
            false,
        );
        let yolo_downgraded = !self.allow_yolo
            && self
                .approval
                .read(cx)
                .selected_value()
                .is_some_and(|value| value == "yolo");
        let description = div().py(px(SPACE_2)).child(
            Textarea::new(&self.about)
                .text_size(px(UI_TEXT))
                .min_h(px(80.))
                .accessibility_label(format!("Profile description. {}", pages::DESCRIPTION_HELP)),
        );
        let advanced = Button::new("profile-advanced")
            .ghost()
            .text_size(px(UI_TEXT))
            .label("Advanced")
            .accessibility_label(if self.advanced {
                "Collapse advanced profile options"
            } else {
                "Expand advanced profile options"
            })
            .icon(
                gpui_cn::Icon::from(if self.advanced {
                    gpui_kit::assets::IconName::ChevronDown
                } else {
                    gpui_kit::assets::IconName::ChevronRight
                })
                .size(px(ICON)),
            )
            .h(px(CONTROL))
            .on_click(cx.listener(|view, _, _, cx| {
                view.advanced = !view.advanced;
                cx.notify();
            }));
        div()
            .id("profile-editor")
            .role(AccessibleRole::Group)
            .aria_label("Profile editor")
            .flex()
            .flex_col()
            .child(
                self.field(
                    "name",
                    "Name",
                    Input::new(&self.name)
                        .disabled(self.inherited.is_some())
                        .text_size(px(UI_TEXT))
                        .h(px(ROW))
                        .accessibility_label("Profile name"),
                    Some(&self.name),
                    self.name_error.as_deref(),
                    cx,
                ),
            )
            .child(self.field("agent", "Agent", agent_select, None, None, cx))
            .when(!shell, |form| {
                form.child(self.field("model", "Model", model_input, None, model_error, cx))
            })
            .child(self.field("approval", "Approval", approval, None, None, cx))
            .when(!shell, |form| {
                form.child(self.field(
                    "review",
                    "Human review",
                    settings_select(
                        "profile-human-review",
                        &self.human_review,
                        "Use project setting",
                        "Human review for profile",
                        false,
                    ),
                    None,
                    None,
                    cx,
                ))
            })
            .when(!shell, |form| {
                form.child(self.field(
                    "approve_plan",
                    "Ask me before starting",
                    settings_select(
                        "profile-plan-approval",
                        &self.plan_approval,
                        "Use project setting",
                        "Ask me before starting for profile",
                        false,
                    ),
                    None,
                    None,
                    cx,
                ))
            })
            .when(matches!(agent.as_str(), "claude" | "codex"), |form| {
                form.child(
                    self.field(
                        "computer_use",
                        "Computer use",
                        Switch::new("profile-computer-use")
                            .checked(self.computer_use)
                            .accessibility_label("Attach Treadle computer-use tools")
                            .on_change(cx.listener(|view, checked, _, cx| {
                                view.computer_use = *checked;
                                view.apply("computer_use", cx);
                            })),
                        None,
                        None,
                        cx,
                    ),
                )
            })
            .when(yolo_downgraded, |form| {
                form.child(div().id("approval-note").child(metadata(
                    "Yolo runs as auto until Allow yolo approval is enabled in Safety.",
                )))
            })
            .child(self.field("about", "Description", description, None, None, cx))
            .child(div().flex().items_start().child(advanced))
            .when(self.advanced, |form| {
                form.child(
                    self.field(
                        "args",
                        "Extra arguments (JSON)",
                        Input::new(&self.args)
                            .text_size(px(UI_TEXT))
                            .h(px(ROW))
                            .accessibility_label("Advanced agent arguments as JSON"),
                        Some(&self.args),
                        self.args_error.as_deref(),
                        cx,
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn profile_name_errors_belong_to_the_name_and_native_prefix_is_not_repeated() {
        let profiles = std::collections::BTreeMap::from([("fast".into(), Profile::default())]);
        for name in [
            "",
            " fast",
            "fast ",
            "smith:visual",
            "codex:fast",
            "bad\nname",
        ] {
            assert!(profile_name_error(name, None, &profiles).is_some());
        }
        assert!(profile_name_error("fast", None, &profiles).is_some());
        assert!(profile_name_error("fast", Some("fast"), &profiles).is_none());
        let native = NativeProfile {
            name: "codex:fast".into(),
            source: "codex".into(),
            native_source: None,
            agent: "codex".into(),
            model: None,
            config_path: None,
            enabled: true,
            approval: "ask".into(),
            about: "Fast code".into(),
        };
        assert_eq!(profile_display_name(&native), "fast");
    }

    #[gpui_kit::test]
    fn agent_picker_lists_the_registry_and_marks_missing_commands(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |window, cx| {
                cx.new(|cx| {
                    let mut editor = ProfileEditor::new(
                        None,
                        Profile {
                            agent: "custom".into(),
                            ..Default::default()
                        },
                        Models::default(),
                        None,
                        false,
                        window,
                        cx,
                    );
                    let mut agents = crate::ui::test_support::agents();
                    agents
                        .iter_mut()
                        .find(|agent| agent.name == "pi")
                        .unwrap()
                        .installed = false;
                    editor.set_agents(&agents, window, cx);
                    editor
                })
            })
            .unwrap()
        });
        window
            .update(cx, |editor, _, cx| {
                let items: Vec<_> = editor
                    .agent
                    .read(cx)
                    .entries()
                    .iter()
                    .filter_map(|entry| match entry {
                        gpui_cn::SelectEntry::Item(item) => {
                            Some((item.value().as_str(), item.label().as_ref()))
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    items,
                    [
                        ("claude", "Claude"),
                        ("codex", "Codex"),
                        ("smith", "Smith"),
                        ("grok", "Grok"),
                        ("pi", "pi (not installed)"),
                        ("custom", "custom"),
                        ("shell", "Shell")
                    ]
                );
                assert_eq!(
                    editor.agent.read(cx).selected_value().map(String::as_str),
                    Some("custom")
                );
            })
            .unwrap();
    }

    #[test]
    fn model_suggestions_are_scoped_to_agent_and_free_text_is_allowed() {
        let models: super::Models = serde_json::from_value(serde_json::json!({
            "claude": ["opus", "sonnet"], "codex": ["gpt-6.1-sol"], "smith": ["visual-model"]
        }))
        .unwrap();
        assert_eq!(models.for_agent("claude"), ["opus", "sonnet"]);
        assert_eq!(models.for_agent("codex"), ["gpt-6.1-sol"]);
        assert_eq!(models.for_agent("smith"), ["visual-model"]);
        assert!(models.for_agent("shell").is_empty());
        assert!(models.for_agent("unknown").is_empty());
        assert_eq!(
            super::profile_model("claude", "future-model")
                .unwrap()
                .as_deref(),
            Some("future-model")
        );
        assert_eq!(super::profile_model("claude", "").unwrap(), None);
        assert_eq!(
            super::profile_model("shell", "ignored-model").unwrap(),
            None
        );
        for invalid in [
            "two words",
            " opus",
            "opus ",
            "model\n",
            "model\t",
            "model\0",
            "a\u{2003}b",
        ] {
            assert!(
                super::profile_model("codex", invalid)
                    .unwrap()
                    .as_ref()
                    .is_some_and(|value| !value
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control())),
                "{invalid:?}"
            );
        }
    }
}
