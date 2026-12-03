use super::*;

impl Settings {
    pub(super) fn review_page(&self, cx: &mut Context<Self>) -> Div {
        let id = "review-profile";
        let title = "Review profile";
        let about = "Runs before a task is marked ready.";
        let error = self.review_error();
        let select = settings_select(
            id,
            &self.reviewer,
            "Choose profile",
            match error {
                Some(error) => format!("{title}: {error}"),
                None => title.into(),
            },
            self.busy(),
        );
        let control = div()
            .min_w(px(SETTINGS_SELECT_MIN_WIDTH))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .child(
                div()
                    .flex_none()
                    .min_w_0()
                    .child(error_frame(select, error.is_some())),
            )
            .when(self.draft.review.profile.is_some(), |control| {
                control.child(
                    Button::new(SharedString::from(format!("clear-{id}")))
                        .ghost()
                        .icon(Icon::from(IconName::X).size(px(ICON)))
                        .accessibility_label(format!("Clear {title} profile"))
                        .h(px(CONTROL))
                        .w(px(CONTROL))
                        .flex_none()
                        .disabled(self.busy())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.draft.review.profile = None;
                            view.profile_errors.clear();
                            view.rebuild_reviewer(cx);
                            view.commit("review-profile", cx);
                        })),
                )
            });
        div()
            .child(self.section("WORKFLOW"))
            .child(
                div()
                    .when(!self.row_matches("review-human"), |row| row.hidden())
                    .child(self.setting_row(
                        "review-human",
                        "Human review",
                        "Require your approval before a task is done.",
                        settings_select(
                            "review-human",
                            &self.human_review,
                            "Off",
                            "Human review",
                            self.busy(),
                        ),
                    )),
            )
            .child(self.toggle_row(
                "review-enabled",
                "Review each finished branch",
                "",
                self.draft.review.enabled,
                cx,
            ))
            .child(
                div()
                    .when(!self.row_matches(id), |row| row.hidden())
                    .child(self.setting_row_failing(id, title, about, control, None, error)),
            )
            .child(
                self.setting_row(
                    "review-instructions",
                    "Review instructions",
                    "Added to the end of every review brief.",
                    div()
                        .w(px(SETTINGS_SELECT_WIDTH))
                        .py(px(SPACE_2))
                        .child(error_frame(
                            Textarea::new(&self.review_instructions)
                                .id("review-instructions-input")
                                .text_size(px(UI_TEXT))
                                .accessibility_label("Review instructions")
                                .disabled(self.busy()),
                            self.row_error("review-instructions").is_some(),
                        )),
                ),
            )
            .child(self.toggle_row(
                "review-close-after-verdict",
                "Close reviewers after their verdict",
                "The verdict and summary stay in the workspace report.",
                self.draft.review.close_after_verdict,
                cx,
            ))
            .child(self.toggle_row(
                "review-hibernate-on-pass",
                "Hibernate the worker after its review passes",
                "Busy workers wait until idle.",
                self.draft.review.hibernate_on_pass,
                cx,
            ))
            .child(self.toggle_row(
                "review-auto-fix",
                "Send review findings back to the worker",
                "Wake the worker and wait until idle before sending findings.",
                self.draft.review.auto_fix,
                cx,
            ))
            .child(
                div()
                    .when(!self.row_matches("review-auto-fix-rounds"), |row| {
                        row.hidden()
                    })
                    .child(self.setting_row_labelled(
                        "review-auto-fix-rounds",
                        "Automatic fix rounds",
                        "Maximum automatic rounds per task. Zero disables automatic fixes.",
                        number::field(
                            "review-auto-fix-rounds",
                            &self.review_fix_rounds,
                            "Automatic fix rounds",
                            self.busy(),
                        ),
                        Some(&self.review_fix_rounds),
                    )),
            )
    }
}

impl Settings {
    pub(crate) fn commit_review_instructions(&mut self, cx: &mut Context<Self>) {
        let text = self.review_instructions.read(cx).value();
        let text = text.trim();
        if text.chars().count() > 4_000 {
            self.row_errors.insert(
                "review-instructions".into(),
                "Use at most 4,000 characters for review instructions.".into(),
            );
            cx.notify();
            return;
        }
        let instructions = (!text.is_empty()).then(|| text.to_owned());
        if instructions.as_deref() != self.draft.local_review_instructions() {
            self.draft.review.instructions = instructions;
            self.commit("review-instructions", cx);
        }
    }

    fn review_error(&self) -> Option<&'static str> {
        self.draft.review_error(&self.native)
    }

    pub(crate) fn rebuild_reviewer(&mut self, cx: &mut Context<Self>) {
        let profiles = self.profiles();
        let mut entries = Vec::<SelectEntry<String>>::new();
        for (group, test) in [("Treadle", 0), ("Native", 1), ("Project", 2)] {
            let items: Vec<_> = profiles
                .iter()
                .filter(|p| match test {
                    0 => p.source == "global",
                    2 => p.editable() && p.source != "global",
                    _ => !p.editable(),
                })
                .map(|p| {
                    SelectItem::new(p.name.clone(), p.name.clone())
                        .description(if p.enabled {
                            match p.source.as_str() {
                                "global" => "Global",
                                "project" | "treadle" => "Project",
                                "override" => "Overridden here",
                                _ => "Native",
                            }
                        } else {
                            "Disabled in Profiles"
                        })
                        .disabled(!p.enabled)
                })
                .collect();
            if !items.is_empty() {
                entries.push(SelectEntry::label(group));
                entries.extend(items.into_iter().map(Into::into));
            }
        }
        let selected = self.draft.review.profile.clone().unwrap_or_default();
        self.reviewer.update(cx, |state, cx| {
            state.set_entries(entries, cx);
            state.set_selected([selected], cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn instructions_field_stays_visible_with_validation_errors_in_both_scopes(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt as _;
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
            cx.update_global::<crate::workbench::Workbench, _>(|state, _| {
                state.project_name = Some("Fixture".into());
            });
        });
        for global in [false, true] {
            let mut settings = None;
            let window = cx.open_window(size(px(720.), px(750.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut view = Settings::new(endpoint.clone(), window, cx);
                    view.load_generation += 1;
                    view.load_state = ConfigLoad::Idle;
                    let mut config = Config::default();
                    config.global = global;
                    config.review.instructions =
                        Some("Check text clarity.\nFlag unnecessary complexity.".into());
                    view.baseline = Some(config.clone());
                    view.install(config, window, cx);
                    view.app_scope = global;
                    view.select_launch_page("review", cx);
                    view
                });
                settings = Some(view.clone());
                gpui_kit::base::Root::new(view, window, cx)
            });
            let settings = settings.unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                settings.update(cx, |view, cx| {
                    view.review_instructions.update(cx, |input, cx| {
                        input.set_value("x".repeat(4_001), window, cx);
                        cx.emit(InputEvent::Blur);
                    });
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                assert!(
                    settings
                        .read(cx)
                        .row_error("review-instructions")
                        .unwrap()
                        .contains("4,000")
                );
                window.render_frame(cx);
                assert!(window.find("review-instructions-input").visible());
                window.remove_window();
            })
            .unwrap();
        }
    }

    #[test]
    fn instructions_edit_only_the_selected_layer_and_keep_the_scoped_save_path() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "review":{"instructions":"Project rules"},
            "_layers":{
                "global":{"review":{"instructions":"Global rules"}},
                "project":{"review":{"instructions":"Project rules"}},
                "global_effective":{"review":{"instructions":"Global rules"}},
                "global_path":"/home/config.json","project_path":"/repo/config.json","errors":[]
            }
        }))
        .unwrap();
        assert_eq!(config.local_review_instructions(), Some("Project rules"));
        assert_eq!(
            config.global_config().local_review_instructions(),
            Some("Global rules")
        );
        assert_eq!(
            Config::row_path("review-instructions"),
            Some(vec!["review".into(), "instructions".into()])
        );
        assert!(config.row_overridden("review-instructions"));
        let mut project = config.clone();
        project.review.instructions = Some("Saved project rules".into());
        let saved = serde_json::to_value(&project).unwrap();
        assert_eq!(saved["review"]["instructions"], "Saved project rules");
        assert!(project.reset("review-instructions"));
        assert!(project.review.instructions.is_none());
        project.layers.as_mut().unwrap().project = serde_json::json!({});
        project.review.instructions = Some("Global rules".into());
        assert!(
            project.local_review_instructions().is_none(),
            "inherited rules must not be copied into the project editor"
        );
        assert!(search::rows().iter().any(
            |row| row.id == "review-instructions" && row.score("review.instructions").is_some()
        ));
    }

    #[test]
    fn auto_fix_rows_round_trip_reset_and_follow_scope_markers() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "review":{"auto_fix":false,"auto_fix_rounds":5,"future":7},
            "_layers":{
                "global":{"review":{"auto_fix":true,"auto_fix_rounds":3}},
                "project":{"review":{"auto_fix":false,"auto_fix_rounds":5}},
                "global_effective":{"review":{"auto_fix":true,"auto_fix_rounds":3}},
                "global_path":"/home/config.json","project_path":"/repo/config.json","errors":[]
            }
        }))
        .unwrap();
        for row in ["review-auto-fix", "review-auto-fix-rounds"] {
            assert!(config.row_overridden(row));
            assert!(config.modified(row));
            assert!(config.reset(row));
        }
        assert!(config.review.auto_fix);
        assert_eq!(config.review.auto_fix_rounds, 3);
        assert_eq!(config.review.extra["future"], 7);
        let mut global = config.global_config();
        global.reset("review-auto-fix-rounds");
        assert_eq!(global.review.auto_fix_rounds, 2);
        assert_eq!(
            serde_json::from_value::<Config>(serde_json::to_value(&config).unwrap()).unwrap(),
            config
        );
        assert_eq!(
            number::commit("99", number::spec("review-auto-fix-rounds")).0,
            5
        );
        assert_eq!(
            number::commit("0", number::spec("review-auto-fix-rounds")).0,
            0
        );
    }

    #[test]
    fn reviewer_close_defaults_off_and_survives_settings_edits() {
        let old: Config =
            serde_json::from_str(r#"{"review":{"enabled":true,"profile":"codex"}}"#).unwrap();
        assert!(!old.review.close_after_verdict);
        for close in [false, true] {
            let mut draft = old.clone();
            draft.review.close_after_verdict = close;
            assert_eq!(draft != old, close);
            draft.notify.done = true;
            let saved = serde_json::to_value(&draft).unwrap();
            assert_eq!(saved["review"]["close_after_verdict"], close);
            let reloaded: Config = serde_json::from_value(saved).unwrap();
            assert_eq!(draft, reloaded);
            assert_eq!(reloaded.review.profile, old.review.profile);
        }
    }

    #[test]
    fn worker_hibernate_on_pass_defaults_on_round_trips_and_resets_independently() {
        let mut draft: Config =
            serde_json::from_str(r#"{"review":{"profile":"codex","future":7}}"#).unwrap();
        assert!(draft.review.hibernate_on_pass);
        draft.review.hibernate_on_pass = false;
        assert!(draft.modified("review-hibernate-on-pass"));
        draft.notify.done = true;
        let saved = serde_json::to_value(&draft).unwrap();
        assert_eq!(saved["review"]["hibernate_on_pass"], false);
        let mut reloaded: Config = serde_json::from_value(saved).unwrap();
        assert_eq!(reloaded, draft);
        assert!(reloaded.reset("review-hibernate-on-pass"));
        assert!(reloaded.review.hibernate_on_pass);
        assert!(!reloaded.modified("review-hibernate-on-pass"));
        assert_eq!(reloaded.review.profile.as_deref(), Some("codex"));
        assert_eq!(reloaded.review.extra["future"], 7);
        assert!(reloaded.notify.done);
    }

    #[test]
    fn review_chooses_best_enabled_profile_and_repairs_removal() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "profiles":{"a-code":{"agent":"codex"},"claude":{"agent":"claude"},"z-review":{"agent":"codex"}},
            "review":{"enabled":true}
        })).unwrap();
        assert_eq!(config.repair_review(&[]).as_deref(), Some("Using z-review"));
        config.set_profile_enabled("z-review", false).unwrap();
        assert_eq!(config.repair_review(&[]).as_deref(), Some("Using claude"));
        config.profiles.remove("claude");
        assert_eq!(config.repair_review(&[]).as_deref(), Some("Using a-code"));
        config.set_profile_enabled("a-code", false).unwrap();
        assert_eq!(
            config.repair_review(&[]).as_deref(),
            Some("Review is off until a profile is enabled.")
        );
        assert!(!config.review.enabled);
        assert_eq!(config.review_error(&[]), None);
    }
}
