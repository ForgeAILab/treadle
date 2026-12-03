use super::*;

pub(crate) struct CheckEditor {
    pub key: u64,
    pub paths: Entity<TextareaState>,
    pub command: Entity<InputState>,
    extra: BTreeMap<String, serde_json::Value>,
}

impl Settings {
    pub(crate) fn rebuild_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_slots.update(cx, |input, cx| {
            input.set_value(self.draft.checks.max_parallel.to_string(), window, cx)
        });
        let settings = self.draft.merge.clone();
        self.merge_auto.update(cx, |select, cx| {
            select.set_selected([settings.auto.clone()], cx)
        });
        self.merge_check_timeout.update(cx, |input, cx| {
            input.set_value(settings.check_timeout.to_string(), window, cx)
        });
        self.merge_resolve_timeout.update(cx, |input, cx| {
            input.set_value(settings.resolve_timeout.to_string(), window, cx)
        });
        self.merge_checks.clear();
        for entry in settings.entries() {
            self.push_merge_check(entry, window, cx);
        }
    }

    fn push_merge_check(&mut self, entry: MergeCheck, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.merge_next_key;
        self.merge_next_key += 1;
        let paths = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .default_value(entry.paths.join("\n"))
        });
        let command = cx.new(|cx| InputState::new(window, cx).default_value(entry.run));
        cx.subscribe(&paths, move |view, _, event, cx| {
            if !view.merge_checks.iter().any(|editor| editor.key == key) {
                return;
            }
            if matches!(event, InputEvent::Blur) {
                view.commit_merge_checks(cx);
            } else if matches!(event, InputEvent::Change) {
                view.row_errors.remove(&format!("merge-check-{key}"));
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&command, move |view, _, event, cx| {
            if !view.merge_checks.iter().any(|editor| editor.key == key) {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.commit_merge_checks(cx);
            } else if matches!(event, InputEvent::Change) {
                view.row_errors.remove(&format!("merge-check-{key}"));
                cx.notify();
            }
        })
        .detach();
        self.merge_checks.push(CheckEditor {
            key,
            paths,
            command,
            extra: entry.extra,
        });
    }

    pub(crate) fn commit_merge_checks(&mut self, cx: &mut Context<Self>) {
        if self.app_scope {
            return;
        }
        let mut entries = Vec::new();
        let mut valid = true;
        for editor in &self.merge_checks {
            let entry = MergeCheck {
                paths: editor
                    .paths
                    .read(cx)
                    .value()
                    .lines()
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
                    .map(str::to_owned)
                    .collect(),
                run: editor.command.read(cx).value().to_string(),
                extra: editor.extra.clone(),
            };
            let row = format!("merge-check-{}", editor.key);
            self.row_errors.remove(&row);
            if let Err(error) = entry.validate() {
                valid = false;
                self.row_errors.insert(row, error);
            }
            entries.push(entry);
        }
        if valid {
            self.draft.merge.check = if entries.is_empty() {
                None
            } else {
                Some(MergeChecks::Scoped(entries))
            };
            self.commit("merge-checks", cx);
        }
        cx.notify();
    }

    pub(crate) fn commit_merge_timeout(&mut self, row: &str, cx: &mut Context<Self>) {
        if self.app_scope {
            return;
        }
        let input = if row == "merge-check-timeout" {
            &self.merge_check_timeout
        } else {
            &self.merge_resolve_timeout
        };
        match input.read(cx).value().trim().parse::<u64>() {
            Ok(value) if row != "merge-check-timeout" || value > 0 => {
                if row == "merge-check-timeout" {
                    self.draft.merge.check_timeout = value;
                } else {
                    self.draft.merge.resolve_timeout = value;
                }
                self.commit(row, cx);
            }
            _ => {
                self.row_errors.insert(
                    row.into(),
                    if row == "merge-check-timeout" {
                        "Enter at least 1 second"
                    } else {
                        "Enter zero or more seconds"
                    }
                    .into(),
                );
                cx.notify();
            }
        }
    }

    pub(super) fn merge_page(&self, cx: &mut Context<Self>) -> Div {
        let overridden = !self.app_scope
            && self
                .draft
                .layers
                .as_ref()
                .is_some_and(|layers| layers.project["merge"].get("auto").is_some());
        let control = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(SPACE_1))
            .child(settings_select(
                "merge-auto-select",
                &self.merge_auto,
                "Off",
                "Auto-merge",
                self.busy(),
            ))
            .when(!self.app_scope && self.draft.layers.is_some(), |control| {
                control.child(
                    Button::new("merge-auto-inheritance")
                        .ghost()
                        .label(if overridden {
                            "Use All projects"
                        } else {
                            "Override"
                        })
                        .accessibility_label(if overridden {
                            "Use auto-merge from All projects"
                        } else {
                            "Override auto-merge for this project"
                        })
                        .disabled(self.busy())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.writer.operation(
                                &view.endpoint,
                                false,
                                "merge-auto",
                                Some(vec!["merge".into(), "auto".into()]),
                                if overridden {
                                    None
                                } else {
                                    Some(serde_json::json!(view.draft.merge.auto))
                                },
                                None,
                            );
                            cx.notify();
                        })),
                )
            });
        let mut page = div()
            .child(self.section("WORKFLOW"))
            .child(self.setting_row(
            "merge-auto",
            "Auto-merge",
            "Finished work joins the merge queue after its review passes or when review is off.",
            control,
        ));
        page = page.child(self.setting_row_labelled(
            "checks-max-parallel", "Parallel checks",
            "Machine-wide slots for builds and tests. The merge queue goes first; agents can keep editing.",
            number::field("checks-max-parallel", &self.check_slots, "Parallel checks", self.busy()),
            Some(&self.check_slots),
        ));
        if self.app_scope {
            return page;
        }
        let mut checks = div().flex().flex_col().gap(px(SPACE_2));
        if self.merge_checks.is_empty() {
            checks = checks.child(metadata("No check commands"));
        }
        for (index, editor) in self.merge_checks.iter().enumerate() {
            let key = editor.key;
            let row = format!("merge-check-{key}");
            let error = self.row_error(&row);
            checks = checks.child(
                div()
                    .id(SharedString::from(row.clone()))
                    .role(AccessibleRole::Group)
                    .aria_label(format!("Check {}", index + 1))
                    .py(px(SPACE_2))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_1))
                    .border_b_1()
                    .border_color(rgb(GUIDE))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(row_text().child(format!("Check {}", index + 1)))
                            .child(
                                Button::new(SharedString::from(format!("remove-{row}")))
                                    .ghost()
                                    .label("Remove")
                                    .accessibility_label(format!("Remove check {}", index + 1))
                                    .disabled(self.busy())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.merge_checks.retain(|editor| editor.key != key);
                                        view.row_errors.remove(&format!("merge-check-{key}"));
                                        view.commit_merge_checks(cx);
                                    })),
                            ),
                    )
                    .child(
                        metadata("Paths, one pattern per line")
                            .id(SharedString::from(format!("merge-paths-label-{key}"))),
                    )
                    .child(error_frame(
                        Textarea::new(&editor.paths)
                            .id(SharedString::from(format!("merge-paths-{key}")))
                            .accessibility_label(format!(
                                "Paths for check {}, one pattern per line",
                                index + 1
                            ))
                            .disabled(self.busy()),
                        error.is_some(),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .child(
                                metadata("Command")
                                    .id(SharedString::from(format!("merge-command-label-{key}"))),
                            )
                            .children(
                                error
                                    .clone()
                                    .map(|error| error_mark(format!("error-{row}"), error)),
                            ),
                    )
                    .child(error_frame(
                        Input::new(&editor.command)
                            .id(SharedString::from(format!("merge-command-{key}")))
                            .accessibility_label(format!("Command for check {}", index + 1))
                            .disabled(self.busy()),
                        error.is_some(),
                    )),
            );
        }
        checks = checks.child(
            Button::new("add-merge-check")
                .outline()
                .label("Add check")
                .disabled(self.busy())
                .on_click(cx.listener(|view, _, window, cx| {
                    view.push_merge_check(
                        MergeCheck {
                            paths: vec!["**".into()],
                            run: String::new(),
                            extra: BTreeMap::new(),
                        },
                        window,
                        cx,
                    );
                    if let Some(editor) = view.merge_checks.last() {
                        editor.command.focus_handle(cx).focus(window, cx);
                    }
                    cx.notify();
                })),
        );
        page = page
            .child(
                self.section_with_error(
                    "CHECK COMMANDS",
                    self.row_error("merge-checks")
                        .map(|error| error_mark("error-merge-checks", error)),
                ),
            )
            .child(
                div()
                    .when(!self.row_matches("merge-checks"), |row| row.hidden())
                    .child(checks),
            )
            .child(self.section("TIMEOUTS"));
        for (id, label, about, input) in [
            (
                "merge-check-timeout",
                "Check timeout",
                "Seconds for each check attempt.",
                &self.merge_check_timeout,
            ),
            (
                "merge-resolve-timeout",
                "Resolution timeout",
                "Seconds to wait for a resolver. Zero holds immediately.",
                &self.merge_resolve_timeout,
            ),
        ] {
            page = page.child(self.setting_row_labelled(
                id,
                label,
                about,
                number::field(id, input, label, self.busy()),
                Some(input),
            ));
        }
        page
    }
}
