use super::*;
use crate::memory_model::Note;
use crate::ui::memory_panel::{Closed, NoteView, Saved};

impl Settings {
    pub(in crate::settings) fn edit_note(
        &mut self,
        note: Option<Note>,
        user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let adding = note.is_none();
        let editor = cx.new(|cx| NoteView::new(self.endpoint.clone(), note, user, window, cx));
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&editor, |view, _, event: &Saved, cx| {
            view.memory.update(cx, |memory, cx| {
                memory.notes.retain(|note| note.id != event.0.id);
                memory.notes.push(event.0.clone());
                cx.notify();
            });
        })
        .detach();
        cx.subscribe(&editor, |view, _, _: &Closed, cx| {
            view.memory_editor = None;
            cx.notify();
        })
        .detach();
        if adding {
            editor.update(cx, |editor, cx| editor.focus_title(window, cx));
        }
        self.memory_editor = Some(editor);
        cx.notify();
    }

    pub(in crate::settings) fn load_memory(&mut self, cx: &mut Context<Self>) {
        if self.memory_endpoint.as_ref() == Some(&self.endpoint) {
            return;
        }
        self.memory_endpoint = Some(self.endpoint.clone());
        self.memory_generation = self.memory_generation.wrapping_add(1);
        let generation = self.memory_generation;
        self.memory.update(cx, |memory, cx| memory.loading(cx));
        let endpoint = self.endpoint.clone();
        let response = super::super::background(move || {
            daemon::request_json::<Vec<Note>>(&endpoint, "GET", "/api/memory?scope=all", None)
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = response.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.memory_generation != generation {
                        return;
                    }
                    let failed = result.is_err();
                    view.memory.update(cx, |memory, cx| match result {
                        Ok(notes) => memory.replace(notes, cx),
                        Err(error) => memory.disconnected(error, cx),
                    });
                    if failed {
                        view.memory_endpoint = None;
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn open_memory_area(
        &mut self,
        area: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_scope(false, window, cx);
        self.memory_editor = None;
        self.query.clear();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.select_launch_page("memory", cx);
        self.memory
            .update(cx, |memory, cx| memory.filter_area(area, window, cx));
    }

    pub(super) fn memory_page(&self, cx: &mut Context<Self>) -> Div {
        if let Some(editor) = &self.memory_editor {
            return div().child(editor.clone());
        }
        self.memory.update(cx, |memory, cx| {
            if memory.user != self.app_scope {
                memory.user = self.app_scope;
                cx.notify();
            }
        });
        div()
            .when(self.section_matches("NOTES"), |page| {
                page.child(self.section("NOTES")).child(self.memory.clone())
            })
            .when(!self.app_scope && self.section_matches("STORAGE"), |page| {
                page.child(self.section("STORAGE")).child(self.toggle_row(
                    "memory-track",
                    "Track memory in git",
                    "Project notes can be committed. User memory stays local.",
                    self.draft.memory.track_in_git,
                    cx,
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt;

    fn note(id: &str, scope: &str) -> Note {
        Note {
            id: id.into(),
            scope: scope.into(),
            kind: if scope == "user" {
                "preference"
            } else {
                "convention"
            }
            .into(),
            area: "general".into(),
            title: format!("{scope} note"),
            body: "Note body".into(),
            author: "user".into(),
            status: "active".into(),
            created: 1,
            updated: 1,
        }
    }

    #[test]
    fn notes_and_conventions_find_memory() {
        for query in ["memory", "notes", "conventions"] {
            assert!(search::rows().iter().any(|row| row.page == Page::Memory
                && row.section == "NOTES"
                && row.score(query).is_some()));
        }
    }

    #[gpui_kit::test]
    fn scope_selects_notes_and_project_only_storage(cx: &mut TestAppContext) {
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
        let mut settings = None;
        let window = cx.open_window(size(px(900.), px(750.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Settings::new(endpoint.clone(), window, cx);
                view.load_generation += 1;
                view.load_state = ConfigLoad::Idle;
                view.baseline = Some(Config::default());
                view.memory_endpoint = Some(endpoint);
                view.memory.update(cx, |memory, cx| {
                    memory.replace(vec![note("project", "project"), note("user", "user")], cx)
                });
                view.select_page(Page::Memory, cx);
                view
            });
            settings = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let settings = settings.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("memory-note-project").visible());
            assert!(window.try_find("memory-note-user").is_none());
            assert!(window.find("memory-track").visible());
            window.click("settings-all-projects", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(settings.read(cx).app_scope);
            assert!(window.find("memory-note-user").visible());
            assert!(window.try_find("memory-note-project").is_none());
            assert!(window.try_find("memory-track").is_none());
            settings.update(cx, |view, cx| {
                let mut other = note("other", "project");
                other.area = "other".into();
                other.body = "general appears here too".into();
                view.memory.update(cx, |memory, cx| {
                    memory.notes.push(other);
                    cx.notify();
                });
                view.query = "Profiles".into();
                view.open_memory_area("general".into(), window, cx);
            });
            window.render_frame(cx);
            assert!(!settings.read(cx).app_scope);
            assert_eq!(settings.read(cx).page, Page::Memory);
            assert!(settings.read(cx).query.is_empty());
            assert!(window.find("memory-note-project").visible());
            assert!(window.try_find("memory-note-other").is_none());
            let memory = settings.read(cx).memory.clone();
            memory.update(cx, |memory, cx| {
                memory
                    .query
                    .update(cx, |input, cx| input.set_value("", window, cx));
            });
            window.render_frame(cx);
            assert!(window.find("memory-note-other").visible());
            settings.update(cx, |view, cx| {
                view.switch_scope(false, window, cx);
                view.select_page(Page::Workspaces, cx);
            });
            window.render_frame(cx);
            assert!(window.try_find("memory-track").is_none());
        })
        .unwrap();
    }
}
