use super::*;
use gpui_kit::base::Selectable as _;
use std::collections::BTreeMap;

pub(super) struct FolderActions {
    endpoint: Endpoint,
    workspace: Option<String>,
    conflicts: Vec<daemon::FolderCopyConflict>,
    choices: BTreeMap<String, String>,
    pending: bool,
    completed: bool,
    error: Option<String>,
}

impl FolderActions {
    pub(super) fn new(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            workspace: None,
            conflicts: Vec::new(),
            choices: BTreeMap::new(),
            pending: false,
            completed: false,
            error: None,
        }
    }

    fn select(&mut self, workspace: String, cx: &mut Context<Self>) {
        if self.workspace.as_ref() == Some(&workspace) {
            return;
        }
        self.workspace = Some(workspace);
        self.conflicts.clear();
        self.choices.clear();
        self.pending = false;
        self.completed = false;
        self.error = None;
        cx.notify();
    }

    fn ready(&self) -> bool {
        !self.pending
            && !self.completed
            && self
                .conflicts
                .iter()
                .all(|conflict| self.choices.contains_key(&conflict.path))
    }

    fn choose(&mut self, path: String, choice: &str, cx: &mut Context<Self>) {
        if !self.pending {
            self.choices.insert(path, choice.into());
            cx.notify();
        }
    }

    fn accept(
        &mut self,
        id: &str,
        result: Result<Vec<daemon::FolderCopyConflict>, String>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.as_deref() != Some(id) {
            return;
        }
        self.pending = false;
        match result {
            Ok(conflicts) => {
                self.completed = conflicts.is_empty();
                self.conflicts = conflicts;
                self.choices
                    .retain(|path, _| self.conflicts.iter().any(|conflict| &conflict.path == path));
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(id) = self.workspace.clone() else {
            return;
        };
        self.pending = true;
        self.error = None;
        let endpoint = self.endpoint.clone();
        let choices = self.choices.clone();
        let requested = id.clone();
        let updates = crate::settings::background(move || {
            daemon::settle_folder_workspace(&endpoint, &requested, true, &choices)
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| view.accept(&id, result, cx));
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for FolderActions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .id("folder-copy-back")
            .test_support()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .p(px(SPACE_3))
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .text_size(px(UI_TEXT));
        if self.completed {
            return body
                .child(muted("Files copied. Workspace settled."))
                .into_any_element();
        }
        if !self.conflicts.is_empty() {
            let mut rows = div()
                .id("folder-copy-conflicts")
                .max_h(px(ROW * 6.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(SPACE_2));
            for (index, conflict) in self.conflicts.iter().enumerate() {
                let path = conflict.path.clone();
                let choice = self.choices.get(&path).map(String::as_str);
                let keep = path.clone();
                let use_workspace = path.clone();
                rows = rows.child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_1))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(path.clone()),
                        )
                        .child(
                            muted(conflict.reason.clone())
                                .text_size(px(DETAIL_TEXT))
                                .whitespace_normal(),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(SPACE_1))
                                .child(
                                    Button::new(SharedString::from(format!("folder-keep-{index}")))
                                        .outline()
                                        .label("Keep main")
                                        .accessibility_label(format!("Keep main for {path}"))
                                        .selected(choice == Some("keep_main"))
                                        .when(choice == Some("keep_main"), |button| {
                                            button.bg(rgb(SELECTED))
                                        })
                                        .disabled(self.pending)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.choose(keep.clone(), "keep_main", cx)
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("folder-use-{index}")))
                                        .outline()
                                        .label("Use workspace")
                                        .accessibility_label(format!("Use workspace for {path}"))
                                        .selected(choice == Some("use_workspace"))
                                        .when(choice == Some("use_workspace"), |button| {
                                            button.bg(rgb(SELECTED))
                                        })
                                        .disabled(self.pending)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.choose(use_workspace.clone(), "use_workspace", cx)
                                        })),
                                ),
                        ),
                );
            }
            body = body
                .child(muted("Choose what to keep for each file."))
                .child(rows);
        }
        body.child(
            div()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_2))
                .child(
                    Button::new("folder-copy-submit")
                        .primary()
                        .label(if self.pending {
                            "Copying files…"
                        } else if self.conflicts.is_empty() {
                            "Copy files to main folder"
                        } else {
                            "Copy selected files and settle"
                        })
                        .disabled(!self.ready())
                        .on_click(cx.listener(|view, _, _, cx| view.submit(cx))),
                )
                .children(
                    self.error
                        .clone()
                        .map(|error| crate::ui::kit::ErrorMark::new("folder-copy-error", error)),
                )
                .child(
                    muted("Copies changes, then drops this workspace.")
                        .text_size(px(DETAIL_TEXT))
                        .whitespace_normal(),
                ),
        )
        .into_any_element()
    }
}

impl ReportView {
    pub(super) fn folder_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(task) = self.task.as_ref().filter(|task| {
            task.id != "root"
                && task.branch.is_none()
                && task.worktree.is_some()
                && task.workspace.is_none()
                && !task.settled
        }) else {
            return div().into_any_element();
        };
        self.folder_actions
            .update(cx, |view, cx| view.select(task.id.clone(), cx));
        self.folder_actions.clone().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt;

    #[gpui_kit::test]
    fn folder_copy_submit_click_starts_one_request(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = saved.clone();
        let window = cx.open_window(size(px(460.), px(300.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = FolderActions::new(Endpoint::parse("http://127.0.0.1:9").unwrap());
                view.select("t1".into(), cx);
                view
            });
            captured.replace(Some(view.clone()));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = saved.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("folder-copy-back").bounds().size.width <= px(460.));
            window.click("folder-copy-submit", cx);
            assert!(view.read(cx).pending);
            window.click("folder-copy-submit", cx);
            assert!(view.read(cx).pending);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn folder_copy_back_choices_pending_and_errors_render(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = saved.clone();
        let window = cx.open_window(size(px(460.), px(440.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = FolderActions::new(Endpoint::parse("http://127.0.0.1:9").unwrap());
                view.select("t1".into(), cx);
                view.accept(
                    "t1",
                    Ok(vec![
                        daemon::FolderCopyConflict {
                            path: "idea.txt".into(),
                            reason: "Main changed".into(),
                        },
                        daemon::FolderCopyConflict {
                            path: "notes.txt".into(),
                            reason: "Main changed".into(),
                        },
                    ]),
                    cx,
                );
                view
            });
            captured.replace(Some(view.clone()));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = saved.borrow_mut().take().unwrap();
        view.read_with(cx, |view, _| assert!(!view.ready()));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("folder-keep-0", cx);
            window.render_frame(cx);
            window.click("folder-use-1", cx);
        })
        .unwrap();
        view.update(cx, |view, cx| {
            assert!(view.ready());
            assert_eq!(view.choices["idea.txt"], "keep_main");
            assert_eq!(view.choices["notes.txt"], "use_workspace");
            view.pending = true;
            assert!(!view.ready());
            view.choose("idea.txt".into(), "use_workspace", cx);
            assert_eq!(view.choices["idea.txt"], "keep_main");
            view.accept("t1", Err("Copy failed; workspace kept".into()), cx);
            assert!(!view.pending && view.ready());
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let error = window.find("folder-copy-error");
            assert_eq!(error.label(), Some("Error: Copy failed; workspace kept"));
            assert!(
                error.bounds().left() >= window.find("folder-copy-submit").bounds().right(),
                "the ⚠ follows the copy button"
            );
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.select("t2".into(), cx);
            view.accept("t1", Ok(Vec::new()), cx);
            assert!(!view.completed);
            assert!(view.conflicts.is_empty() && view.choices.is_empty());
            view.accept("t2", Ok(Vec::new()), cx);
            assert!(view.completed && !view.ready());
        });
    }
}
