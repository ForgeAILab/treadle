use super::*;

impl Settings {
    pub(crate) fn select_fixture(
        &mut self,
        options: &crate::fixture::Options,
        cx: &mut Context<Self>,
    ) {
        self.select_launch_page(&options.page, cx);
        if let Some(mode) = &options.remote_state {
            self.remote
                .update(cx, |view, _| view.configure_fixture(mode));
        }
        self.launch_note = options.note.clone();
        self.launch_hibernation = options.open_hibernation;
    }

    pub(super) fn apply_fixture_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.baseline.is_none() || self.load_state.busy() {
            return;
        }
        if self.page == Page::Memory
            && !self.memory.read(cx).is_loading()
            && let Some(id) = self.launch_note.take()
        {
            let scope = if self.app_scope { "user" } else { "project" };
            let note = self
                .memory
                .read(cx)
                .notes
                .iter()
                .find(|note| note.id == id && note.scope == scope)
                .cloned();
            if let Some(note) = note {
                self.edit_note(Some(note), self.app_scope, window, cx);
            } else {
                self.error = Some(format!("Memory note {id} was not found in this scope."));
            }
        }
        if self.page == Page::Monitor && self.launch_hibernation {
            self.launch_hibernation = false;
            let mode = self.hibernate_mode.clone();
            let owner = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                mode.update(cx, |state, cx| state.open(window, cx));
                let _ = owner.update(cx, |_, cx| cx.notify());
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    fn options(page: &str, scope: &str, detail: &[&str]) -> crate::fixture::Options {
        let mut args = vec![
            "--fixture",
            "/tmp/review",
            "--screen",
            "settings",
            "--page",
            page,
            "--scope",
            scope,
        ];
        args.extend_from_slice(detail);
        crate::fixture::Options::parse(
            &args
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    fn notes() -> Vec<crate::memory_model::Note> {
        [("mfixture-writer", "project"), ("ufixture-style", "user")]
            .into_iter()
            .map(|(id, scope)| crate::memory_model::Note {
                id: id.into(),
                scope: scope.into(),
                kind: if scope == "user" {
                    "preference"
                } else {
                    "fact"
                }
                .into(),
                area: "general".into(),
                title: format!("{scope} fixture note"),
                body: "Fixture note body".into(),
                author: "user".into(),
                status: "active".into(),
                created: 1,
                updated: 1,
            })
            .collect()
    }

    #[gpui_kit::test]
    fn fixture_targets_lists_details_and_open_hibernation_without_clicks(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
            cx.update_global::<crate::workbench::Workbench, _>(|state, _| {
                state.project_name = Some("Fixture".into())
            });
        });
        for (target, user, detail, dropdown) in [
            (options("memory", "project", &[]), false, false, false),
            (options("memory", "all-projects", &[]), true, false, false),
            (
                options("memory", "project", &["--note", "mfixture-writer"]),
                false,
                true,
                false,
            ),
            (
                options("memory", "user", &["--note", "ufixture-style"]),
                true,
                true,
                false,
            ),
            (
                options("monitor", "project", &["--dropdown", "hibernate-mode"]),
                false,
                false,
                true,
            ),
        ] {
            let mut settings = None;
            let window = cx.open_window(size(px(900.), px(750.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut view = Settings::new(endpoint.clone(), window, cx);
                    view.load_generation += 1;
                    view.load_state = ConfigLoad::Idle;
                    let config = Config::default();
                    view.baseline = Some(config.clone());
                    view.install(config, window, cx);
                    view.memory_endpoint = Some(endpoint.clone());
                    if !detail {
                        view.memory
                            .update(cx, |memory, cx| memory.replace(notes(), cx));
                    }
                    view.select_fixture(&target, cx);
                    view
                });
                settings = Some(view.clone());
                gpui_kit::base::Root::new(view, window, cx)
            });
            let settings = settings.unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(settings.read(cx).app_scope, user);
                if detail {
                    assert!(
                        settings.read(cx).memory_editor.is_none(),
                        "wait for the note read"
                    );
                    let memory = settings.read(cx).memory.clone();
                    memory.update(cx, |memory, cx| memory.replace(notes(), cx));
                }
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                if dropdown {
                    assert!(settings.read(cx).hibernate_mode.read(cx).is_open());
                    assert!(!settings.read(cx).launch_hibernation);
                } else if detail {
                    let view = settings.read(cx);
                    assert_eq!(
                        view.memory_editor.as_ref().unwrap().read(cx).name(),
                        format!("{} fixture note", if user { "user" } else { "project" })
                    );
                    assert!(window.find("memory-edit").visible());
                    window.click("memory-breadcrumb", cx);
                } else {
                    assert!(
                        window
                            .find(if user {
                                "memory-note-ufixture-style"
                            } else {
                                "memory-note-mfixture-writer"
                            })
                            .visible()
                    );
                    assert!(
                        window
                            .try_find(if user {
                                "memory-note-mfixture-writer"
                            } else {
                                "memory-note-ufixture-style"
                            })
                            .is_none()
                    );
                }
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                if detail {
                    assert!(
                        settings.read(cx).memory_editor.is_none(),
                        "the fixture opens a detail only once"
                    );
                }
                window.remove_window();
            })
            .unwrap();
        }
    }
}
