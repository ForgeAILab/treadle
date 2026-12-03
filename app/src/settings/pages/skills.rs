use super::*;

impl Settings {
    pub(super) fn agent_skills(&self, cx: &mut Context<Self>) -> Div {
        let mut section_view = div().when(!self.section_matches("INSTALLATION"), |section| section.hidden()).child(self.section_with_error("INSTALLATION", self.skills_error.clone().map(|error| {
                error_mark("agent-skills-error", error).retry(
                    "retry-agent-skills",
                    "Retry checking agent skills",
                    cx.listener(|view, _, _, cx| {
                        if !view.skills_busy {
                            view.load_skills(None, cx)
                        }
                    }),
                )
            })))
            .child(metadata("For a custom Codex folder, run treadle skills install --codex from that shell.")
                .max_w(px(BODY_MAX_WIDTH)).mb(px(SETTINGS_ROW_PADDING)));
        if self.skills_busy {
            section_view = section_view.child(metadata("Checking or updating agent skills…"));
        }
        for skill in &self.skills {
            let agent = skill.agent.clone();
            let uninstall_agent = agent.clone();
            let name = agent_label(&agent).to_owned();
            let about = format!(
                "{}{}",
                skill.label(),
                skill
                    .reason
                    .as_ref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            );
            let controls = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(SPACE_1))
                .when(skill.state == "blocked", |controls| {
                    controls.child(
                        Button::new(SharedString::from(format!("retry-{}-skills", skill.agent)))
                            .outline()
                            .text_size(px(UI_TEXT))
                            .h(px(ROW))
                            .label("Retry")
                            .accessibility_label(format!("Recheck {name} agent skills"))
                            .disabled(self.busy() || self.skills_busy)
                            .on_click(cx.listener(|view, _, _, cx| view.load_skills(None, cx))),
                    )
                })
                .when(skill.can_install(), |controls| {
                    let label = if skill.state == "installed" {
                        "Reinstall"
                    } else {
                        "Install"
                    };
                    controls.child(
                        Button::new(SharedString::from(format!("install-{agent}-skills")))
                            .outline()
                            .text_size(px(UI_TEXT))
                            .h(px(ROW))
                            .label(label)
                            .accessibility_label(format!("{label} {name} agent skills"))
                            .disabled(self.busy() || self.skills_busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.load_skills(Some(("POST", &agent)), cx)
                            })),
                    )
                })
                .when(skill.can_uninstall(), |controls| {
                    controls.child(
                        Button::new(SharedString::from(format!(
                            "uninstall-{}-skills",
                            skill.agent
                        )))
                        .outline()
                        .text_size(px(UI_TEXT))
                        .h(px(ROW))
                        .label("Uninstall")
                        .accessibility_label(format!("Uninstall {name} agent skills"))
                        .disabled(self.busy() || self.skills_busy)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.load_skills(Some(("DELETE", &uninstall_agent)), cx)
                        })),
                    )
                });
            section_view = section_view.child(self.setting_row(
                &format!("{}-skills", skill.agent),
                &name,
                &about,
                controls,
            ));
        }
        if let Some(result) = &self.skills_result {
            section_view = section_view.child(metadata(result.clone()));
        }
        section_view
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AgentSkills {
    pub(crate) agent: String,
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) owned_skills: Option<usize>,
    pub(crate) directory: Option<String>,
    pub(crate) reason: Option<String>,
}

impl AgentSkills {
    pub(crate) fn label(&self) -> &str {
        match self.state.as_str() {
            "installed" => "Installed",
            "unsupported" => "Unsupported",
            "blocked" => "Blocked",
            _ => "Not installed",
        }
    }

    fn can_install(&self) -> bool {
        matches!(self.agent.as_str(), "claude" | "codex")
            && matches!(self.state.as_str(), "installed" | "not_installed")
    }

    fn can_uninstall(&self) -> bool {
        self.directory.is_some()
            && matches!(self.agent.as_str(), "claude" | "codex")
            && self
                .owned_skills
                .map_or(self.state == "installed", |count| count > 0)
    }
}

impl Settings {
    pub(crate) fn load_skills(&mut self, action: Option<(&str, &str)>, cx: &mut Context<Self>) {
        self.skills_busy = true;
        self.skills_error = None;
        self.skills_result = None;
        let generation = self.load_generation;
        loading::debug(generation, "skills-start", serde_json::json!({}));
        let endpoint = self.endpoint.clone();
        let action = action.map(|(method, agent)| (method.to_owned(), agent.to_owned()));
        let message = action.as_ref().map(|(method, agent)| {
            format!(
                "{} skills {}.",
                agent_label(agent),
                if method == "POST" {
                    "installed"
                } else {
                    "uninstalled"
                }
            )
        });
        let updates = background(move || {
            let mut operation_error = None;
            if let Some((method, agent)) = action {
                let selection =
                    serde_json::json!({"claude": agent == "claude", "codex": agent == "codex"});
                let changed = daemon::request_json::<Vec<AgentSkills>>(
                    &endpoint,
                    &method,
                    "/api/skills",
                    Some(selection),
                );
                match changed {
                    Err(error) => operation_error = Some(error),
                    Ok(changed)
                        if method == "POST"
                            && !changed.iter().any(|skill| {
                                skill.agent == agent && skill.state == "installed"
                            }) =>
                    {
                        operation_error = Some(
                            changed
                                .into_iter()
                                .find(|skill| skill.agent == agent)
                                .and_then(|skill| skill.reason)
                                .unwrap_or_else(|| "Agent skills were not installed".into()),
                        );
                    }
                    Ok(_) => {}
                }
            }
            let skills = loading::skills::<Vec<AgentSkills>>(&endpoint)?;
            Ok((skills, operation_error))
        });
        cx.spawn(async move |view, cx| {
            let result = updates
                .recv()
                .await
                .unwrap_or_else(|_| Err("Couldn't check agent skills. Try again.".into()));
            loading::debug(
                generation,
                "skills-result",
                serde_json::json!({"error": result.as_ref().err()}),
            );
            let _ = view.update(cx, |view, cx| {
                if generation != view.load_generation {
                    return;
                }
                view.skills_busy = false;
                match result {
                    Ok((skills, error)) => {
                        view.skills = skills;
                        view.skills_result = error.is_none().then_some(message).flatten();
                        view.skills_error = error;
                    }
                    Err(error) => view.skills_error = Some(error),
                }
                loading::debug(
                    generation,
                    "skills-finish",
                    serde_json::json!({"error": view.skills_error}),
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn skill_cleanup_tracks_owned_files_across_support_and_snapshot_changes() {
        let snapshot = |state, count: Option<usize>| {
            let mut value = serde_json::json!({"agent":"codex", "state":state, "directory":"/fixture/.codex/skills"});
            if let Some(count) = count {
                value["owned_skills"] = count.into();
            }
            serde_json::from_value::<super::AgentSkills>(value).unwrap()
        };
        assert!(!snapshot("not_installed", Some(0)).can_uninstall());
        assert!(!snapshot("unsupported", Some(0)).can_uninstall());
        assert!(snapshot("installed", Some(3)).can_uninstall());
        assert!(snapshot("unsupported", Some(3)).can_uninstall());
        assert!(snapshot("blocked", Some(2)).can_uninstall());
        assert!(!snapshot("blocked", Some(0)).can_uninstall());
        assert!(snapshot("installed", None).can_uninstall());
        assert!(!snapshot("unsupported", None).can_uninstall());
    }
}
